//! The router against the fixtures, hand calculations and the route checker.

use std::path::PathBuf;
use std::process::{Command, Output};

use analog_pcell::{
    check_routes, route, Asymmetry, Defect, InputError, LayoutPlan, NetReport, OrderSearchEnd,
    PairReport, Problem, Route, RouteCause, RouteCheckReport, RouteOutcome, RouteReport,
    RouteStatus, Routes, Segment, ViaChange, MAX_COORDINATE, MAX_SEGMENTS, MAX_VIAS, ROUTES_SCHEMA,
    ROUTE_CHECK_SCHEMA, ROUTE_SCHEMA,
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
                width: s.width,
            })
            .collect(),
        vias: route
            .vias
            .iter()
            .map(|v| ViaChange {
                x: twice - v.x,
                y: v.y,
                count: v.count,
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
    assert_eq!(
        n.vias,
        [ViaChange {
            x: 30,
            y: 10,
            count: 1
        }]
    );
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
                after: vec![],
                rings: vec![],
                ring_count: 0,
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
                after: vec!["dl".into(), "dr".into(), "sl".into()],
                rings: vec![],
                ring_count: 0,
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
                width: s.width,
            })
            .collect(),
        vias: net(routes, "n")
            .vias
            .iter()
            .map(|v| ViaChange {
                x: v.x,
                y: 100 - v.y,
                count: v.count,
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
                width: s.width,
            })
            .collect(),
        vias: net(routes, "e")
            .vias
            .iter()
            .map(|v| ViaChange {
                x: v.x,
                y: 240 - v.y,
                count: v.count,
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

/// A canvas for a bend: `n` comes from the west to (40, 40) and turns north,
/// and `other` is a 20-long wire from its pin `r` at `pin` to `s`, both drawn
/// by `turn` into one of the four bends about (60, 60). The arms end flush at
/// (40, 40); the square a drawn path fills there reaches 5 past it south-east.
fn bend(turn: Turn, pin: (i64, i64), other: bool) -> (Json, Json, Json, Json) {
    let (sx, sy) = turn(pin.0 + 20, pin.1);
    let (px, py) = turn(pin.0, pin.1);
    let (mut problem, plan) = canvas(
        &[("block", (1, 1), "")],
        json!({
            "nets": [{"name": "n", "pins": [{"block": "block", "pin": "p"}, {"block": "block", "pin": "q"}]}],
            "routing": CANVAS_ROUTING(&[])
        }),
    );
    problem["blocks"][0]["obstructs"] = json!([]);
    let mut routes = json!({"schema": ROUTES_SCHEMA, "dbu_nm": 1, "nets": [
        {"name": "n", "segments": [
            {"layer": "m1", "x0": 10, "y0": 40, "x1": 40, "y1": 40},
            {"layer": "m1", "x0": 40, "y0": 40, "x1": 40, "y1": 70}
        ]}
    ]});
    if other {
        problem["blocks"][0]["pins"]
            .as_array_mut()
            .unwrap()
            .extend([
                json!({"name": "r", "x": px, "y": py, "layer": "m1"}),
                json!({"name": "s", "x": sx, "y": sy, "layer": "m1"}),
            ]);
        problem["nets"].as_array_mut().unwrap().push(json!({
            "name": "other", "pins": [{"block": "block", "pin": "r"}, {"block": "block", "pin": "s"}]
        }));
        let (x0, x1) = (px.min(sx), px.max(sx));
        let (y0, y1) = (py.min(sy), py.max(sy));
        routes["nets"].as_array_mut().unwrap().push(json!({
            "name": "other", "segments": [{"layer": "m1", "x0": x0, "y0": y0, "x1": x1, "y1": y1}]
        }));
    }
    let (q0x, q0y) = turn(10, 40);
    let (q1x, q1y) = turn(40, 40);
    let (q2x, q2y) = turn(40, 70);
    let segment = |(x0, y0): (i64, i64), (x1, y1): (i64, i64)| json!({"layer": "m1", "x0": x0.min(x1), "y0": y0.min(y1), "x1": x0.max(x1), "y1": y0.max(y1)});
    routes["nets"][0]["segments"] = json!([
        segment((q0x, q0y), (q1x, q1y)),
        segment((q1x, q1y), (q2x, q2y))
    ]);
    for (name, x, y) in [("p", q0x, q0y), ("q", q2x, q2y)] {
        problem["blocks"][0]["pins"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name": name, "x": x, "y": y, "layer": "m1"}));
    }
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [{"id": "block", "x": 0, "y": 0, "orientation": "none"}]
    });
    (problem, plan, placement, routes)
}

type Turn = fn(i64, i64) -> (i64, i64);

const TURNS: [Turn; 4] = [
    |x, y| (x, y),
    |x, y| (120 - x, y),
    |x, y| (x, 120 - y),
    |x, y| (120 - x, 120 - y),
];

#[test]
fn the_square_a_bend_fills_is_judged_as_wire_metal() {
    for turn in TURNS {
        let judge = |pin: (i64, i64), other: bool| {
            let (problem, plan, placement, routes) = bend(turn, pin, other);
            judge_with(&problem, &plan, &placement, &routes).unwrap()
        };
        // `other`'s pin is 6 from the bend's square on both axes, and 11 from
        // each arm on one: the arms alone leave it clear.
        assert_eq!(
            judge((56, 24), true).defects,
            [Defect::Spacing {
                nets: vec!["n".into(), "other".into()],
                layer: "m1".into(),
                measured: 6,
                required: 10,
            }]
        );
        assert!(judge((61, 24), true).satisfied);
        // Overlapping the square alone is a short, and the 1 left to an arm a spacing.
        assert_eq!(
            judge((47, 34), true).defects,
            [
                Defect::Short {
                    nets: vec!["n".into(), "other".into()],
                    layer: "m1".into(),
                },
                Defect::Spacing {
                    nets: vec!["n".into(), "other".into()],
                    layer: "m1".into(),
                    measured: 1,
                    required: 10,
                },
            ]
        );
        // A keep-out and an obstructing block that reach the quadrant alone.
        let (mut problem, mut plan, mut placement, routes) = bend(turn, (61, 24), false);
        let (kx0, ky0) = turn(41, 36);
        let (kx1, ky1) = turn(44, 39);
        problem["keep_outs"] = json!([{"id": "k", "rect": {
            "x0": kx0.min(kx1), "y0": ky0.min(ky1), "x1": kx0.max(kx1), "y1": ky0.max(ky1)
        }}]);
        assert_eq!(
            judge_with(&problem, &plan, &placement, &routes)
                .unwrap()
                .defects,
            [Defect::KeepOut {
                net: "n".into(),
                keep_out: "k".into(),
                layer: "m1".into(),
            }]
        );
        problem["keep_outs"] = json!([]);
        let (bx0, by0) = turn(50, 20);
        let (bx1, by1) = turn(60, 29);
        problem["blocks"].as_array_mut().unwrap().push(json!({
            "id": "ob", "obstructs": ["m1"], "pins": [],
            "bbox": {"x0": bx0.min(bx1), "y0": by0.min(by1), "x1": bx0.max(bx1), "y1": by0.max(by1)}
        }));
        plan["device_groups"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "ob"}));
        placement["blocks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "ob", "x": 0, "y": 0, "orientation": "none"}));
        let report = judge_with(&problem, &plan, &placement, &routes).unwrap();
        assert_eq!(
            report.defects,
            [Defect::Obstructed {
                net: "n".into(),
                block: "ob".into(),
                layer: "m1".into(),
            }]
        );
        // The square lies within the bounding box of the two arms, so an
        // outline that holds the arms holds the square: it adds no area outside.
        problem["blocks"].as_array_mut().unwrap().pop();
        plan["device_groups"].as_array_mut().unwrap().pop();
        placement["blocks"].as_array_mut().unwrap().pop();
        let (ox0, oy0) = turn(10, 35);
        let (ox1, oy1) = turn(45, 70);
        problem["outline"] =
            json!({"x0": ox0.min(ox1), "y0": oy0.min(oy1), "x1": ox0.max(ox1), "y1": oy0.max(oy1)});
        assert!(
            judge_with(&problem, &plan, &placement, &routes)
                .unwrap()
                .satisfied
        );
    }
}

/// The routed OTA of `gf180mcuD` as committed: its problem, the plan it names,
/// and the placement `place --seed 7 --moves 20000` finds.
fn routed_ota_gf180mcu() -> (Json, Json, Json) {
    let case = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/routed-ota-gf180mcu");
    let read = |name: &str| {
        serde_json::from_str(&std::fs::read_to_string(case.join(name)).unwrap()).unwrap()
    };
    let problem: Json = read("problem.json");
    let plan = read(problem["layout_plan"].as_str().unwrap());
    let placed = |id: &str, x: i64, y: i64, orientation: &str| json!({"id": id, "x": x, "y": y, "orientation": orientation});
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [
            placed("m1", 3360, -770, "none"), placed("m2", 3360, 7930, "mirror_y"),
            placed("m3", -780, 11090, "none"), placed("m4", 6260, 11090, "mirror_x"),
            placed("m5", -980, 2370, "none")
        ],
        "axes": [{"id": "diff", "twice_position": 7160}, {"id": "load", "twice_position": 5480}]
    });
    (problem, plan, placement)
}

#[test]
fn the_router_keeps_every_bend_square_clear_in_the_routed_ota() {
    let (problem, plan, placement) = routed_ota_gf180mcu();
    let report = solve_with(&problem, &plan, &placement);
    assert!(
        matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied),
        "{:?}",
        report.outcome
    );
    // At 0.34 µm on the lattice from y = 0, the planner once drew two bend
    // squares within 0.28 and 0.30 of a pad. No order routes it now; none
    // returns such a route for the checker to refuse.
    let mut tight = problem.clone();
    tight["routing"]["layers"][1]["spacing"] = json!(340);
    tight["routing"]["grid"]["y"] = json!(0);
    let report = solve_with(&tight, &plan, &placement);
    assert!(
        !matches!(&report.outcome, RouteOutcome::Routed { check, .. } if !check.satisfied),
        "{:?}",
        report.outcome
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
    let mut stray = plain.clone();
    stray["blocks"][0]["pins"][0]["layer"] = json!("m1");
    cases.push((stray, "problem: blocks[0].pins[0].layer: needs routing"));
    let mut stray = plain;
    stray["nets"][0]["current"] = json!(1);
    cases.push((stray, "problem: nets[0].current: needs routing"));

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
            width: None,
        })
        .collect();
    routes.nets[0].vias = (0..MAX_VIAS as i64)
        .map(|x| ViaChange { x, y: 20, count: 1 })
        .collect();
    check(&routes).unwrap();

    let segment = routes.nets[0].segments[0].clone();
    routes.nets[0].segments.push(segment);
    assert_eq!(
        check(&routes).unwrap_err().to_string(),
        format!("routes: nets[0].segments: at most {MAX_SEGMENTS} segments")
    );
    routes.nets[0].segments.pop();
    routes.nets[0].vias.push(ViaChange {
        x: 0,
        y: 20,
        count: 1,
    });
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
        vias(&short).contains(&ViaChange {
            x: 10,
            y: 30,
            count: 1
        }),
        "{:?}",
        vias(&short)
    );
    assert!(
        vias(&long).contains(&ViaChange {
            x: 50,
            y: 30,
            count: 1
        }),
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

/// The canvas of the current tests. `lt` and `rt` mirror about `ax`; both
/// draw on `m1` with one pin on it, so a route leaves and meets them through
/// vias. `n` has a pin on each side of the axis, so the pair is routed
/// apart, `n` first and on its own; `mid` draws on nothing and carries the
/// partner net `n2`. The nodes are columns 0, 50, 100, 150 and rows -50, 0, 50.
fn current_case(current: Option<i64>, via_max: i64, via_resistance: i64) -> (Json, Json, Json) {
    let pin = |name: &str, x: i64, y: i64| json!({"name": name, "x": x, "y": y, "layer": "m1"});
    let (mut problem, plan) = small(
        vec![
            json!({"id": "lt", "bbox": {"x0": -30, "y0": -40, "x1": 20, "y1": 10}, "obstructs": ["m1"], "pins": [pin("P", 0, 0)]}),
            json!({"id": "rt", "bbox": {"x0": -30, "y0": -40, "x1": 20, "y1": 10}, "obstructs": ["m1"], "pins": [pin("Q", 0, 0)]}),
            json!({"id": "mid", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}, "obstructs": [], "pins": [pin("a", 0, 0), pin("b", 50, 0)]}),
        ],
        json!({
            "symmetry_axes": [{"id": "ax", "axis": "vertical", "pairs": [{"a": "lt", "b": "rt"}]}],
            "outline": {"x0": -25, "y0": -70, "x1": 175, "y1": 70},
            "nets": [
                {"name": "n", "pins": [{"block": "lt", "pin": "P"}, {"block": "rt", "pin": "Q"}]},
                {"name": "n2", "pins": [{"block": "mid", "pin": "a"}, {"block": "mid", "pin": "b"}]}
            ],
            "routing": {
                "layers": [
                    {"id": "m1", "width": 10, "spacing": 10, "sheet_resistance": 100, "max_current_per_width": 1},
                    {"id": "m2", "width": 10, "spacing": 10, "sheet_resistance": 500, "max_current_per_width": 10}
                ],
                "via": {"size": 10, "resistance": via_resistance, "max_current": via_max},
                "grid": {"pitch": 50, "x": 0, "y": 0},
                "pairs": [{"a": "n", "b": "n2", "axis": "ax"}]
            }
        }),
    );
    if let Some(current) = current {
        problem["nets"][0]["current"] = json!(current);
    }
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [
            {"id": "lt", "x": 0, "y": 0, "orientation": "none"},
            {"id": "rt", "x": 150, "y": 0, "orientation": "mirror_x"},
            {"id": "mid", "x": 0, "y": 50, "orientation": "none"}
        ],
        "axes": [{"id": "ax", "twice_position": 150}]
    });
    (problem, plan, placement)
}

#[test]
fn a_current_widens_both_nets_of_a_pair_and_the_resistance_follows_the_width() {
    // Net n runs from P at (0, 0) to Q at (150, 0), both inside blocks that
    // draw on m1, so it starts and ends with a via. Met1 carries one unit
    // per dbu of width and met2 ten, so a current of 20 asks for 20 dbu of
    // met1 and one of 40 for 40 dbu; met2 keeps its 10. At 1100 mohm a via
    // costs 4.4 met2 steps, and met1 is worth two more vias only once it is
    // wide enough: with no current the whole route stays on met2.
    for (current, width, expected, met1) in [
        (None, 10, 9_700_000u128, false),
        (Some(10), 10, 9_700_000, false),
        (Some(20), 20, 9_650_000, true),
        (Some(40), 40, 9_525_000, true),
    ] {
        let (problem, plan, placement) = current_case(current, 40, 1100);
        let report = solve_with(&problem, &plan, &placement);
        let (routes, nets, pairs) = routed(&report);
        assert!(!pairs[0].mirrored);
        assert_eq!(pairs[0].asymmetry, Some(Asymmetry::CrossesAxis));
        assert!(
            matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied),
            "{current:?}"
        );
        for name in ["n", "n2"] {
            let sizing = nets.iter().find(|n| n.name == name).unwrap();
            assert_eq!(
                sizing
                    .width
                    .as_ref()
                    .map(|w| w.iter().map(|w| w.width).collect::<Vec<_>>()),
                current.map(|_| vec![width, 10]),
                "{current:?}"
            );
            assert_eq!(sizing.vias_per_change, current.map(|_| 1));
            assert_eq!(
                sizing.vias,
                net(routes, name)
                    .vias
                    .iter()
                    .map(|v| v.count)
                    .sum::<usize>()
            );
            for s in &net(routes, name).segments {
                assert_eq!(
                    s.width,
                    (s.layer == "m1" && width != 10).then_some(width),
                    "{current:?}"
                );
            }
        }
        // Four vias at 1100 mohm, 100 dbu of met2 at 500 mohm over 10 dbu,
        // and, when met1 pays, 50 dbu of it at 100 mohm over the width.
        let on_met1: Vec<Option<i64>> = net(routes, "n")
            .segments
            .iter()
            .filter(|s| s.layer == "m1")
            .map(|s| s.width)
            .collect();
        assert_eq!(
            on_met1,
            if met1 { vec![Some(width)] } else { vec![] },
            "{current:?}"
        );
        assert_eq!(
            (nets[0].vias, nets[0].resistance_uohm),
            (if met1 { 4 } else { 2 }, expected),
            "{current:?}"
        );
    }

    // The partner's larger current sizes the pair, and answers for it.
    let (mut problem, plan, placement) = current_case(None, 40, 1100);
    problem["nets"][1]["current"] = json!(40);
    let report = solve_with(&problem, &plan, &placement);
    let (routes, nets, _) = routed(&report);
    assert_eq!(nets[0].width.as_ref().unwrap()[0].width, 40);
    assert!(net(routes, "n")
        .segments
        .iter()
        .any(|s| s.layer == "m1" && s.width == Some(40)));
    problem["routing"]["grid"]["pitch"] = json!(45);
    let (problem, plan) = typed(&problem, &plan);
    let error = route(&problem, &plan, &typed_placement(&placement)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "problem: nets[1].current: needs a width of 40 on layer \"m1\", but the grid's pitch of 45 holds at most 35"
    );
}

#[test]
fn parallel_vias_share_the_current_and_add_their_resistance_divided() {
    // Forty units through vias of 15 need three in parallel at every change,
    // and a wire 30 dbu wide to hold the row. Met2 at 30 dbu is now cheap
    // enough to keep the whole route: 2 x 1100/3 + 150 x 500/30 mohm, which
    // is 3233333.3 microhms.
    let (problem, plan, placement) = current_case(Some(40), 15, 1100);
    let report = solve_with(&problem, &plan, &placement);
    let (routes, nets, _) = routed(&report);
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
    assert_eq!(nets[0].width.as_ref().unwrap()[1].width, 30);
    assert_eq!(nets[0].vias_per_change, Some(3));
    assert!(net(routes, "n").vias.iter().all(|v| v.count == 3));
    assert_eq!(nets[0].vias, 3 * net(routes, "n").vias.len());
    assert_eq!(nets[0].resistance_uohm, 3_233_333);

    // Half rounds up: 32 vias of 1 mohm at each of two changes are 1/16 of
    // a milliohm on top of 40 dbu of met2 at 32 mohm over 32 dbu.
    let pin = |name: &str, x: i64, y: i64| json!({"name": name, "x": x, "y": y, "layer": "m1"});
    let (problem, plan) = small(
        vec![
            json!({"id": "lt", "bbox": {"x0": -10, "y0": -10, "x1": 10, "y1": 10}, "obstructs": ["m1"], "pins": [pin("P", 0, 0)]}),
            json!({"id": "rt", "bbox": {"x0": -10, "y0": -10, "x1": 10, "y1": 10}, "obstructs": ["m1"], "pins": [pin("Q", 0, 0)]}),
            json!({"id": "mid", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}, "obstructs": [], "pins": [pin("a", 0, 0), pin("b", 40, 0)]}),
        ],
        json!({
            "symmetry_axes": [{"id": "ax", "axis": "vertical", "pairs": [{"a": "lt", "b": "rt"}]}],
            "outline": {"x0": -16, "y0": -16, "x1": 56, "y1": 56},
            "nets": [
                {"name": "n", "current": 32, "pins": [{"block": "lt", "pin": "P"}, {"block": "rt", "pin": "Q"}]},
                {"name": "n2", "pins": [{"block": "mid", "pin": "a"}, {"block": "mid", "pin": "b"}]}
            ],
            "routing": {
                "layers": [
                    {"id": "m1", "width": 32, "spacing": 0, "sheet_resistance": 32, "max_current_per_width": 1},
                    {"id": "m2", "width": 32, "spacing": 0, "sheet_resistance": 32, "max_current_per_width": 1}
                ],
                "via": {"size": 1, "resistance": 1, "max_current": 1},
                "grid": {"pitch": 40, "x": 0, "y": 0},
                "pairs": [{"a": "n", "b": "n2", "axis": "ax"}]
            }
        }),
    );
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [
            {"id": "lt", "x": 0, "y": 0, "orientation": "none"},
            {"id": "rt", "x": 40, "y": 0, "orientation": "mirror_x"},
            {"id": "mid", "x": 0, "y": 40, "orientation": "none"}
        ],
        "axes": [{"id": "ax", "twice_position": 40}]
    });
    let report = solve_with(&problem, &plan, &placement);
    let (routes, nets, _) = routed(&report);
    assert!(matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied));
    assert_eq!(
        net(routes, "n").vias,
        [
            ViaChange {
                x: 0,
                y: 0,
                count: 32
            },
            ViaChange {
                x: 40,
                y: 0,
                count: 32
            }
        ]
    );
    assert_eq!((nets[0].vias, nets[0].resistance_uohm), (64, 40_063));
}

/// Every simple path from P to Q on the canvas, as the router sees it: the
/// nodes of a 4 x 3 grid on two layers, with the blocks' boxes widened by
/// the spacing of 10 and `n2`'s pins to avoid. A step costs its layer's
/// sheet resistance times 50 over the width and a via its resistance, both
/// exact in milliohms times the widths' product.
struct Exhaustive {
    width: [i64; 2],
    step: [i128; 2],
    via: i128,
    seen: [bool; 24],
    best: Option<i128>,
    paths: usize,
}

impl Exhaustive {
    /// The boxes of `lt` and `rt` on m1, widened by 10, each with the node
    /// of its pin that stays reachable.
    const BOXES: [(i64, i64, i64, i64, usize, usize); 2] =
        [(-40, -50, 30, 20, 0, 1), (120, -50, 190, 20, 3, 1)];

    /// The least resistance in microhms, rounded half up, and how many
    /// paths were priced.
    fn least(width: [i64; 2], via: i64) -> (u128, usize) {
        let scale = i128::from(width[0]) * i128::from(width[1]);
        let mut search = Exhaustive {
            width,
            step: [
                100 * 50 * i128::from(width[1]),
                500 * 50 * i128::from(width[0]),
            ],
            via: i128::from(via) * scale,
            seen: [false; 24],
            best: None,
            paths: 0,
        };
        search.walk(0, 0, 1, 0);
        let best = search.best.expect("a path exists");
        (((best * 1000 + scale / 2) / scale) as u128, search.paths)
    }

    fn overlaps(a: (i64, i64, i64, i64), b: (i64, i64, i64, i64)) -> bool {
        a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
    }

    fn node(&self, l: usize, i: usize, j: usize) -> usize {
        l * 12 + j * 4 + i
    }

    /// A node's square of its wire's width meets no box, unless the node is
    /// the block's own pin; and `n2`'s pins are nobody else's.
    fn free(&self, l: usize, i: usize, j: usize) -> bool {
        let (cx, cy, w) = (50 * i as i64, 50 * (j as i64 - 1), self.width[l]);
        let square = (cx - w / 2, cy - w / 2, cx + w / 2, cy + w / 2);
        (l == 1
            || !Self::BOXES
                .iter()
                .any(|b| Self::overlaps(square, (b.0, b.1, b.2, b.3)) && (b.4, b.5) != (i, j)))
            && !(l == 0 && j == 2 && i < 2)
    }

    /// The wire of a step meets no box.
    fn clear(&self, l: usize, i0: usize, j0: usize, i1: usize, j1: usize) -> bool {
        if l == 1 {
            return true;
        }
        let half = self.width[0] / 2;
        let (x0, x1) = (50 * i0 as i64, 50 * i1 as i64);
        let (y0, y1) = (50 * (j0 as i64 - 1), 50 * (j1 as i64 - 1));
        let wire = if j0 == j1 {
            (x0.min(x1), y0 - half, x0.max(x1), y0 + half)
        } else {
            (x0 - half, y0.min(y1), x0 + half, y0.max(y1))
        };
        !Self::BOXES
            .iter()
            .any(|b| Self::overlaps(wire, (b.0, b.1, b.2, b.3)))
    }

    fn walk(&mut self, l: usize, i: usize, j: usize, cost: i128) {
        if self.seen[self.node(l, i, j)] || !self.free(l, i, j) {
            return;
        }
        if (l, i, j) == (0, 3, 1) {
            self.paths += 1;
            self.best = Some(self.best.map_or(cost, |b| b.min(cost)));
            return;
        }
        self.seen[self.node(l, i, j)] = true;
        for (di, dj) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
            let (ni, nj) = (i as i64 + di, j as i64 + dj);
            if (0..4).contains(&ni)
                && (0..3).contains(&nj)
                && self.clear(l, i, j, ni as usize, nj as usize)
            {
                self.walk(l, ni as usize, nj as usize, cost + self.step[l]);
            }
        }
        self.walk(1 - l, i, j, cost + self.via);
        self.seen[self.node(l, i, j)] = false;
    }
}

#[test]
fn the_router_agrees_with_an_exhaustive_search_over_every_path() {
    // With the current, met1 is 40 dbu wide and worth two extra vias; without
    // it, met1 stays at 10 dbu and met2 carries the whole route.
    for (current, width, expected, met1) in [
        (None, [10, 10], 9_700_000u128, false),
        (Some(40), [40, 10], 9_525_000, true),
    ] {
        let (problem, plan, placement) = current_case(current, 40, 1100);
        let report = solve_with(&problem, &plan, &placement);
        let (routes, nets, _) = routed(&report);
        let (least, paths) = Exhaustive::least(width, 1100);
        assert!(paths > 500, "{paths} paths");
        assert_eq!(least, expected);
        assert_eq!(nets[0].resistance_uohm, least, "{current:?}");
        let on_met1: Vec<Option<i64>> = net(routes, "n")
            .segments
            .iter()
            .filter(|s| s.layer == "m1")
            .map(|s| s.width)
            .collect();
        assert_eq!(
            on_met1,
            if met1 { vec![Some(40)] } else { vec![] },
            "{current:?}"
        );
    }
}

#[test]
fn the_checker_rejects_a_wire_one_unit_too_narrow_and_a_via_too_few() {
    let judge = |problem: &Json, plan: &Json, placement: &Json, routes: &Json| {
        judge_with(problem, plan, placement, routes).unwrap()
    };
    // Met1 at 40 dbu is worth two extra vias, so the route has a met1 wire.
    let (problem, plan, placement) = current_case(Some(40), 40, 1100);
    let report = solve_with(&problem, &plan, &placement);
    let drawn = serde_json::to_value(routed(&report).0).unwrap();
    assert!(judge(&problem, &plan, &placement, &drawn).satisfied);
    let met1 = drawn["nets"][0]["segments"]
        .as_array()
        .unwrap()
        .iter()
        .position(|s| s["layer"] == "m1")
        .unwrap();
    assert_eq!(drawn["nets"][0]["segments"][met1]["width"], json!(40));

    let mut narrow = drawn.clone();
    narrow["nets"][0]["segments"][met1]["width"] = json!(39);
    assert_eq!(
        judge(&problem, &plan, &placement, &narrow).defects,
        [Defect::Width {
            net: "n".into(),
            layer: "m1".into(),
            measured: 39,
            required: 40
        }]
    );
    // Stating nothing means the layer's width, which is narrower still.
    let mut plain = drawn.clone();
    plain["nets"][0]["segments"][met1]
        .as_object_mut()
        .unwrap()
        .remove("width");
    assert_eq!(
        judge(&problem, &plan, &placement, &plain).defects,
        [Defect::Width {
            net: "n".into(),
            layer: "m1".into(),
            measured: 10,
            required: 40
        }]
    );
    // Without a current, a wire may not be narrower than its layer either.
    let (bare, plan_bare, placement_bare) = current_case(None, 40, 1100);
    let mut hand = drawn;
    hand["nets"][0]["segments"][met1]["width"] = json!(9);
    assert_eq!(
        judge(&bare, &plan_bare, &placement_bare, &hand).defects,
        [Defect::Width {
            net: "n".into(),
            layer: "m1".into(),
            measured: 9,
            required: 10
        }]
    );

    // Three vias of 15 units each carry 40, so every change needs three.
    let (problem, plan, placement) = current_case(Some(40), 15, 1100);
    let report = solve_with(&problem, &plan, &placement);
    let drawn = serde_json::to_value(routed(&report).0).unwrap();
    assert_eq!(drawn["nets"][0]["vias"][0]["count"], json!(3));
    assert!(judge(&problem, &plan, &placement, &drawn).satisfied);
    let mut few = drawn.clone();
    few["nets"][0]["vias"][0]["count"] = json!(2);
    assert_eq!(
        judge(&problem, &plan, &placement, &few).defects,
        [Defect::ViaCount {
            net: "n".into(),
            measured: 2,
            required: 3
        }]
    );
    // A repeated point is not a second via in parallel.
    let mut repeat = drawn;
    let mut single = repeat["nets"][0]["vias"][0].clone();
    single["count"] = json!(1);
    repeat["nets"][0]["vias"]
        .as_array_mut()
        .unwrap()
        .splice(0..1, [single.clone(), single]);
    assert_eq!(
        judge(&problem, &plan, &placement, &repeat).defects,
        [Defect::ViaCount {
            net: "n".into(),
            measured: 1,
            required: 3
        }]
    );
}

#[test]
fn the_checker_sizes_hand_drawn_routes_of_unpaired_nets_too() {
    // `gates` is in no pair, so the router leaves it alone and no grid rule
    // binds it. Its hand-drawn wire and vias are still judged against its
    // own current: 60 units need 60 dbu of met2 at one unit per dbu, and
    // three vias of 20 units at each change. The wire runs at y = 40, where
    // its width stays inside the outline, over vias at the pins.
    let (mut problem, plan) = case(".");
    problem["routing"]["layers"][0]["max_current_per_width"] = json!(1);
    problem["routing"]["layers"][1]["max_current_per_width"] = json!(1);
    problem["routing"]["via"]["max_current"] = json!(20);
    problem["nets"][0]["current"] = json!(60);
    assert_eq!(
        solve_with(&problem, &plan, &json_of(PLACED))
            .outcome
            .status(),
        RouteStatus::Routed
    );
    let routes = json!({"schema": ROUTES_SCHEMA, "dbu_nm": 1, "nets": [
        {"name": "gates", "segments": [
            {"layer": "m2", "x0": 30, "y0": 40, "x1": 190, "y1": 40, "width": 60}
        ], "vias": [{"x": 30, "y": 20, "count": 3}, {"x": 190, "y": 20, "count": 3}]}
    ]});
    assert!(
        judge_with(&problem, &plan, &json_of(PLACED), &routes)
            .unwrap()
            .satisfied
    );
    // At the layer's width the wire is too thin, and no longer reaches
    // the vias 20 dbu away, so the net opens as well.
    let mut narrow = routes.clone();
    narrow["nets"][0]["segments"][0]
        .as_object_mut()
        .unwrap()
        .remove("width");
    assert_eq!(
        judge_with(&problem, &plan, &json_of(PLACED), &narrow)
            .unwrap()
            .defects,
        [
            Defect::Open {
                net: "gates".into(),
                pieces: 2
            },
            Defect::Width {
                net: "gates".into(),
                layer: "m2".into(),
                measured: 10,
                required: 60
            },
        ]
    );
    let mut few = routes;
    few["nets"][0]["vias"][1]["count"] = json!(2);
    assert_eq!(
        judge_with(&problem, &plan, &json_of(PLACED), &few)
            .unwrap()
            .defects,
        [Defect::ViaCount {
            net: "gates".into(),
            measured: 2,
            required: 3
        }]
    );
}

#[test]
fn via_squares_form_a_row_that_takes_part_in_every_geometric_rule() {
    // A change of three 10 dbu squares at (50, 40) is a row from x = 35 to
    // 65 on both layers. Below it, a stub of another net on m2 keeps the
    // spacing of 10 with its top edge at y = 25, and loses by one unit at
    // y = 26; to the right, a stub on m1 keeps it at x = 75 and loses at 74.
    // The squares touch one another, so the net stays connected.
    let pin = |name: &str, x: i64, y: i64, layer: &str| json!({"name": name, "x": x, "y": y, "layer": layer});
    let (mut problem, plan) = small(
        vec![
            json!({"id": "source", "bbox": {"x0": 0, "y0": 0, "x1": 20, "y1": 20}, "obstructs": [], "pins": [pin("p", 10, 10, "m1")]}),
            json!({"id": "sink", "bbox": {"x0": 0, "y0": 0, "x1": 20, "y1": 20}, "obstructs": [], "pins": [pin("q", 10, 10, "m2")]}),
            json!({"id": "low", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}, "obstructs": [], "pins": [pin("r", 0, 0, "m2"), pin("s", 40, 0, "m2")]}),
            json!({"id": "side", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}, "obstructs": [], "pins": [pin("r", 0, 0, "m1"), pin("s", 30, 0, "m1")]}),
        ],
        json!({
            "outline": {"x0": 0, "y0": 0, "x1": 200, "y1": 120},
            "nets": [
                {"name": "n", "pins": [{"block": "source", "pin": "p"}, {"block": "sink", "pin": "q"}]}
            ],
            "routing": CANVAS_ROUTING(&[])
        }),
    );
    for (name, block) in [("below", "low"), ("right", "side")] {
        problem["nets"].as_array_mut().unwrap().push(json!({
            "name": name, "pins": [{"block": block, "pin": "r"}, {"block": block, "pin": "s"}]
        }));
    }
    let placement = |low_y: i64, side_x: i64| {
        json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [
                {"id": "source", "x": 0, "y": 0, "orientation": "none"},
                {"id": "sink", "x": 60, "y": 30, "orientation": "none"},
                {"id": "low", "x": 30, "y": low_y, "orientation": "none"},
                {"id": "side", "x": side_x, "y": 40, "orientation": "none"}
            ]
        })
    };
    let routes = json!({"schema": ROUTES_SCHEMA, "dbu_nm": 1, "nets": [
        {"name": "n", "segments": [
            {"layer": "m1", "x0": 10, "y0": 10, "x1": 50, "y1": 10},
            {"layer": "m1", "x0": 50, "y0": 10, "x1": 50, "y1": 40},
            {"layer": "m2", "x0": 50, "y0": 40, "x1": 70, "y1": 40}
        ], "vias": [{"x": 50, "y": 40, "count": 3}]},
        {"name": "below", "segments": [{"layer": "m2", "x0": 30, "y0": 20, "x1": 70, "y1": 20}]},
        {"name": "right", "segments": [{"layer": "m1", "x0": 80, "y0": 40, "x1": 110, "y1": 40}]}
    ]});
    let spacing = |nets: &[&str], layer: &str| Defect::Spacing {
        nets: nets.iter().map(|n| n.to_string()).collect(),
        layer: layer.into(),
        measured: 9,
        required: 10,
    };
    assert!(
        judge_with(&problem, &plan, &placement(20, 80), &routes)
            .unwrap()
            .satisfied
    );
    assert_eq!(
        judge_with(&problem, &plan, &placement(21, 80), &routes)
            .unwrap()
            .defects,
        [spacing(&["n", "below"], "m2")]
    );
    assert_eq!(
        judge_with(&problem, &plan, &placement(20, 79), &routes)
            .unwrap()
            .defects,
        [spacing(&["n", "right"], "m1")]
    );
}

#[test]
fn currents_are_validated_by_path_and_answer_for_their_net() {
    let (base, plan, placement) = current_case(Some(40), 40, 1100);
    let mut cases: Vec<(Json, String)> = Vec::new();
    let mut p = base.clone();
    p["nets"][0]["current"] = json!(-1);
    cases.push((
        p,
        "problem: nets[0].current: -1 is outside 0..=1073741824".to_string(),
    ));
    let mut p = base.clone();
    p["routing"]["layers"][0]["max_current_per_width"] = json!(0);
    cases.push((
        p,
        "problem: routing.layers[0].max_current_per_width: 0 is outside 1..=1073741824".to_string(),
    ));
    let mut p = base.clone();
    p["routing"]["via"]["max_current"] = json!(0);
    cases.push((
        p,
        "problem: routing.via.max_current: 0 is outside 1..=1073741824".to_string(),
    ));
    let mut p = base.clone();
    p["routing"]["layers"][1]
        .as_object_mut()
        .unwrap()
        .remove("max_current_per_width");
    cases.push((
        p,
        "problem: nets[0].current: needs routing.layers[1].max_current_per_width on layer \"m2\""
            .to_string(),
    ));
    let mut p = base.clone();
    p["routing"]["via"]
        .as_object_mut()
        .unwrap()
        .remove("max_current");
    cases.push((
        p,
        "problem: nets[0].current: needs routing.via.max_current".to_string(),
    ));
    // A width the grid cannot hold, named for the net that asked for it:
    // five vias of 8 units need a 50 dbu row, and so does a current of 80.
    let mut p = base.clone();
    p["routing"]["via"]["max_current"] = json!(8);
    cases.push((p, "problem: nets[0].current: needs a width of 50 on layer \"m1\", but the grid's pitch of 50 holds at most 40".to_string()));
    let mut p = base.clone();
    p["nets"][1]["current"] = json!(80);
    cases.push((p, "problem: nets[1].current: needs a width of 80 on layer \"m1\", but the grid's pitch of 50 holds at most 40".to_string()));
    // More vias than a routes document holds; a current that fits no grid
    // is otherwise caught by the width first.
    let mut p = base.clone();
    p["routing"]["via"]["max_current"] = json!(1);
    cases.push((p, "problem: nets[0].current: needs a width of 400 on layer \"m1\", but the grid's pitch of 50 holds at most 40".to_string()));
    let mut p = base.clone();
    p["nets"][0]["current"] = json!(5000);
    p["routing"]["via"]["max_current"] = json!(1);
    cases.push((p, "problem: nets[0].current: needs 5000 vias at each layer change, above the 4096 a routes document holds".to_string()));
    // A width above the bound is an input error, not an overflow. The
    // current alone cannot ask for one, since it is bounded like the width;
    // the via row can, here three squares of 2^29 dbu.
    let mut p = base.clone();
    p["routing"]["layers"][0]["width"] = json!(536_870_912);
    p["routing"]["layers"][1]["width"] = json!(536_870_912);
    p["routing"]["via"]["size"] = json!(536_870_912);
    p["routing"]["via"]["max_current"] = json!(1);
    p["routing"]["layers"][1]["max_current_per_width"] = json!(1);
    p["routing"]["grid"]["pitch"] = json!(MAX_COORDINATE);
    p["nets"][0]["current"] = json!(3);
    cases.push((
        p,
        "problem: nets[0].current: needs a width of 1610612736 on layer \"m1\", above 1073741824"
            .to_string(),
    ));
    for (problem, expected) in &cases {
        let (problem, plan) = typed(problem, &plan);
        let error = match route(&problem, &plan, &typed_placement(&placement)) {
            Err(error) => error.to_string(),
            Ok(report) => panic!("{expected}: but it routed {report:?}"),
        };
        assert!(
            error.contains(expected.as_str()),
            "{error}\n  should contain {expected}"
        );
    }
}

#[test]
fn a_routes_document_states_its_widths_and_counts_within_bounds() {
    let (problem, plan, placement) = current_case(Some(40), 15, 1100);
    let mut routes = json!({"schema": ROUTES_SCHEMA, "dbu_nm": 1, "nets": [
        {"name": "n", "segments": [{"layer": "m2", "x0": 0, "y0": 0, "x1": 150, "y1": 0, "width": 30}],
         "vias": [{"x": 0, "y": 0, "count": 3}, {"x": 150, "y": 0, "count": 3}]}
    ]});
    assert!(
        judge_with(&problem, &plan, &placement, &routes)
            .unwrap()
            .satisfied
    );
    let out_of = |routes: &Json| {
        judge_with(&problem, &plan, &placement, routes)
            .unwrap_err()
            .to_string()
    };
    routes["nets"][0]["segments"][0]["width"] = json!(0);
    assert_eq!(
        out_of(&routes),
        "routes: nets[0].segments[0].width: 0 is outside 1..=1073741824"
    );
    routes["nets"][0]["segments"][0]["width"] = json!(MAX_COORDINATE + 1);
    assert_eq!(
        out_of(&routes),
        "routes: nets[0].segments[0].width: 1073741825 is outside 1..=1073741824"
    );
    routes["nets"][0]["segments"][0]["width"] = json!(30);
    routes["nets"][0]["vias"][0]["count"] = json!(0);
    assert_eq!(
        out_of(&routes),
        "routes: nets[0].vias[0].count: 0 is outside 1..=4096"
    );
    routes["nets"][0]["vias"][0]["count"] = json!(MAX_VIAS + 1);
    assert_eq!(
        out_of(&routes),
        format!(
            "routes: nets[0].vias[0].count: {} is outside 1..={MAX_VIAS}",
            MAX_VIAS + 1
        )
    );
    // An explicit null is not an omission, and a fractional count is not one.
    let mut null = routes.clone();
    null["nets"][0]["segments"][0]["width"] = Json::Null;
    assert!(out_of(&null).contains("nets[0].segments[0].width"));
    let mut half = routes;
    half["nets"][0]["vias"][0]["count"] = json!(1.5);
    assert!(out_of(&half).contains("nets[0].vias[0].count"));

    // The router's document states only what differs from the layer, reads
    // back, and states nothing at all without a current.
    let report = solve_with(&problem, &plan, &placement);
    let text = serde_json::to_string(routed(&report).0).unwrap();
    assert!(
        text.contains(r#""width":30"#) && text.contains(r#""count":3"#),
        "{text}"
    );
    assert_eq!(&Routes::from_json(&text).unwrap(), routed(&report).0);
    let (problem, plan, placement) = current_case(None, 40, 1100);
    let report = solve_with(&problem, &plan, &placement);
    let text = serde_json::to_string(routed(&report).0).unwrap();
    assert!(!text.contains("width") && !text.contains("count"), "{text}");
}

/// A mirrored pair, `n` and `n2`, among three unpaired nets of 2, 3 and 4
/// pins, which `nets[]` lists around it.
fn unpaired_case() -> (Json, Json, Json) {
    let small_block = |id| (id, (20, 20), "p,10,10");
    let mut blocks: Vec<CanvasBlock> = vec![
        ("lt", (20, 20), "p,10,10"),
        ("rt", (20, 20), "p,10,10"),
        ("mid", (40, 20), "dL,10,10 dR,30,10"),
    ];
    let ids = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    blocks.extend(ids.map(small_block));
    let net = |name: &str, pins: &[(&str, &str)]| {
        let pins: Vec<Json> = pins
            .iter()
            .map(|(block, pin)| json!({"block": block, "pin": pin}))
            .collect();
        json!({"name": name, "pins": pins})
    };
    let mut routing = CANVAS_ROUTING(&[json!({"a": "n", "b": "n2", "axis": "diff"})]);
    routing["route_unpaired"] = json!(true);
    let (problem, plan) = canvas(
        &blocks,
        json!({
            "symmetry_axes": [{"id": "diff", "axis": "vertical", "pairs": [{"a": "lt", "b": "rt"}], "self_symmetric": ["mid"]}],
            "outline": {"x0": 0, "y0": 0, "x1": 420, "y1": 240},
            "nets": [
                net("x", &[("a", "p"), ("b", "p")]),
                net("n", &[("lt", "p"), ("mid", "dL")]),
                net("y", &[("c", "p"), ("d", "p"), ("e", "p")]),
                net("n2", &[("rt", "p"), ("mid", "dR")]),
                net("z", &[("f", "p"), ("g", "p"), ("h", "p"), ("i", "p")])
            ],
            "routing": routing
        }),
    );
    let at = |id: &str, x: i64, y: i64| json!({"id": id, "x": x, "y": y, "orientation": "none"});
    let mut placed = vec![
        at("lt", 0, 0),
        json!({"id": "rt", "x": 200, "y": 0, "orientation": "mirror_x"}),
        at("mid", 80, 80),
    ];
    for (k, id) in ids.iter().enumerate() {
        placed.push(at(id, 40 * k as i64, if k % 2 == 0 { 160 } else { 200 }));
    }
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": placed,
        "axes": [{"id": "diff", "twice_position": 200}]
    });
    (problem, plan, placement)
}

/// The routed names, after asserting nothing is left out or defective.
fn complete(report: &RouteReport) -> Vec<&str> {
    let RouteOutcome::Routed {
        routes,
        nets,
        check,
        not_routed,
        not_routed_count,
        ..
    } = &report.outcome
    else {
        panic!("{:?}", report.outcome);
    };
    assert!(not_routed.is_empty());
    assert_eq!(*not_routed_count, 0);
    assert!(check.satisfied, "{check:?}");
    assert_eq!(check.defect_count, 0);
    let names: Vec<&str> = routes.nets.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        nets.iter().map(|n| n.name.as_str()).collect::<Vec<_>>()
    );
    names
}

#[test]
fn unpaired_nets_are_routed_after_the_pairs_in_document_order() {
    let (mut problem, plan, placement) = unpaired_case();
    let report = solve_with(&problem, &plan, &placement);
    assert_eq!(complete(&report), ["n", "n2", "x", "y", "z"]);
    let (routes, _, pairs) = routed(&report);
    assert!(pairs[0].mirrored);
    assert_eq!(pairs[0].resistance_mismatch_uohm, 0);
    assert_eq!(
        net(routes, "n2").segments,
        mirrored(net(routes, "n"), 200).segments
    );
    let bytes = |r: &RouteReport| serde_json::to_string(r).unwrap();
    assert_eq!(
        bytes(&report),
        bytes(&solve_with(&problem, &plan, &placement))
    );

    problem["routing"]["pairs"] = json!([]);
    let report = solve_with(&problem, &plan, &placement);
    assert_eq!(complete(&report), ["x", "n", "y", "n2", "z"]);
}

#[test]
fn an_unpaired_net_without_a_path_names_every_net_before_it() {
    let (mut problem, plan, placement) = unpaired_case();
    // Over the second pin of `z`, block `g` at (240, 160).
    problem["keep_outs"] =
        json!([{"id": "k", "rect": {"x0": 240, "y0": 160, "x1": 260, "y1": 180}}]);
    let report = solve_with(&problem, &plan, &placement);
    assert_eq!(
        report.outcome,
        RouteOutcome::Failed {
            cause: RouteCause::NoRoute {
                net: "z".into(),
                after: ["n", "n2", "x", "y"].map(String::from).to_vec(),
                rings: vec![],
                ring_count: 0,
            }
        }
    );
}

#[test]
fn an_unpaired_current_meets_the_pitch_only_when_the_net_is_routed() {
    let (mut problem, plan, placement) = unpaired_case();
    for layer in problem["routing"]["layers"].as_array_mut().unwrap() {
        layer["max_current_per_width"] = json!(1);
    }
    problem["routing"]["via"]["max_current"] = json!(100);
    problem["nets"][0]["current"] = json!(11);
    let error = |problem: &Json| {
        let (problem, plan) = typed(problem, &plan);
        route(&problem, &plan, &typed_placement(&placement))
    };
    assert!(error(&problem)
        .unwrap_err()
        .to_string()
        .starts_with("problem: nets[0].current: needs a width of 11"));
    problem["routing"]["route_unpaired"] = json!(false);
    assert!(error(&problem).is_ok());

    // A wider unpaired net that fits is drawn at its width.
    problem["routing"]["route_unpaired"] = json!(true);
    problem["routing"]["grid"]["pitch"] = json!(40);
    problem["routing"]["grid"]["x"] = json!(20);
    problem["nets"][0]["current"] = json!(20);
    let mut wide = placement.clone();
    let mut wide_problem = problem.clone();
    // Every pin onto the coarser grid, about the same axis.
    for block in wide["blocks"].as_array_mut().unwrap() {
        for field in ["x", "y"] {
            block[field] = json!(2 * block[field].as_i64().unwrap());
        }
    }
    for block in wide_problem["blocks"].as_array_mut().unwrap() {
        for field in ["x1", "y1"] {
            block["bbox"][field] = json!(2 * block["bbox"][field].as_i64().unwrap());
        }
        for pin in block["pins"].as_array_mut().unwrap() {
            for field in ["x", "y"] {
                pin[field] = json!(2 * pin[field].as_i64().unwrap());
            }
        }
    }
    wide["axes"][0]["twice_position"] = json!(400);
    wide_problem["outline"] = json!({"x0": 0, "y0": 0, "x1": 840, "y1": 480});
    wide_problem["routing"]["grid"]["y"] = json!(20);
    let report = solve_with(&wide_problem, &plan, &wide);
    assert_eq!(complete(&report), ["n", "n2", "x", "y", "z"]);
    let (routes, nets, _) = routed(&report);
    let x = nets.iter().find(|n| n.name == "x").unwrap();
    assert!(x.width.as_ref().unwrap().iter().all(|w| w.width == 20));
    assert!(net(routes, "x")
        .segments
        .iter()
        .all(|s| s.width == Some(20)));
}

#[test]
fn routing_unpaired_nets_bounds_the_number_of_nets() {
    let pins: String = (0..514).map(|k| format!("p{k},10,10 ")).collect();
    let pins: &'static str = pins.leak();
    let nets: Vec<Json> = (0..257)
        .map(|n| {
            let pin = |k: usize| json!({"block": "a", "pin": format!("p{k}")});
            json!({"name": format!("u{n}"), "pins": [pin(2 * n), pin(2 * n + 1)]})
        })
        .collect();
    let mut routing = CANVAS_ROUTING(&[]);
    routing["route_unpaired"] = json!(true);
    let (problem, _) = canvas(
        &[("a", (20, 20), pins)],
        json!({"nets": nets, "routing": routing}),
    );
    assert_eq!(
        Problem::from_json(&problem.to_string())
            .and_then(|p| {
                let plan = json!({"device_groups": [{"id": "a"}]});
                let placement = json!({
                    "schema": "analog-pcell.placement/1", "dbu_nm": 1,
                    "blocks": [{"id": "a", "x": 0, "y": 0}]
                });
                route(
                    &p,
                    &LayoutPlan::from_json(&plan.to_string())?,
                    &typed_placement(&placement),
                )
            })
            .unwrap_err()
            .to_string(),
        "problem: nets: at most 256 nets with routing.route_unpaired"
    );
}

/// The derived OTA of `fixtures/placed-ota`: its `seed 7` placement, on `li1`
/// with pin tracks, every net unpaired.
fn ota_case(max_attempts: Option<usize>) -> (Json, Json, Json) {
    let (mut problem, plan) = case("ota");
    if let Some(limit) = max_attempts {
        problem["routing"]["max_order_attempts"] = json!(limit);
    }
    (problem, plan, json_of("ota/placement.json"))
}

/// The problem with the unpaired entries of `nets[]` permuted into `order`.
fn reordered(problem: &Json, order: &[String]) -> Json {
    let mut replay = problem.clone();
    let by_name = |name: &String| {
        let nets = problem["nets"].as_array().unwrap();
        nets.iter().find(|n| n["name"] == **name).unwrap().clone()
    };
    let mut next = order.iter();
    for net in replay["nets"].as_array_mut().unwrap() {
        if order.iter().any(|name| net["name"] == **name) {
            *net = by_name(next.next().unwrap());
        }
    }
    replay["routing"]
        .as_object_mut()
        .unwrap()
        .remove("max_order_attempts");
    replay
}

fn clean(report: &RouteReport) -> bool {
    matches!(&report.outcome, RouteOutcome::Routed { check, .. } if check.satisfied)
}

/// Replays the order a search reports, with the search off.
fn assert_replays(problem: &Json, plan: &Json, placement: &Json, report: &RouteReport) {
    let order = report.order_search.as_ref().unwrap().order.clone().unwrap();
    let replay = solve_with(&reordered(problem, &order), plan, placement);
    assert_eq!(replay.order_search, None);
    assert_eq!(replay.outcome, report.outcome);
}

/// Without `max_order_attempts`, the bytes are those of the router before the
/// search existed, captured from it.
#[test]
fn without_the_search_reports_and_exit_codes_are_as_before() {
    let dir = fixtures().join("ota");
    let placement = dir.join("placement.json");
    let run_on = |problem: &std::path::Path| {
        route_command(problem.to_str().unwrap(), placement.to_str().unwrap(), &[])
    };
    let failed = run_on(&dir.join("problem.json"));
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(failed.stdout).unwrap(),
        read("ota/baseline-no-route.json")
    );

    let (problem, _, _) = ota_case(None);
    let order = ["VOUT", "TAIL", "N1", "VDD"].map(String::from);
    let scratch = std::env::temp_dir().join(format!("analog-pcell-order-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::copy(dir.join("plan.json"), scratch.join("plan.json")).unwrap();
    std::fs::write(
        scratch.join("problem.json"),
        reordered(&problem, &order).to_string(),
    )
    .unwrap();
    let routed = run_on(&scratch.join("problem.json"));
    assert_eq!(routed.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(routed.stdout).unwrap(),
        read("ota/baseline-routed.json")
    );

    // With the search, the exit code follows the outcome.
    for (limit, code) in [(120, 0), (1, 1)] {
        let (problem, _, _) = ota_case(Some(limit));
        std::fs::write(scratch.join("problem.json"), problem.to_string()).unwrap();
        let output = run_on(&scratch.join("problem.json"));
        assert_eq!(output.status.code(), Some(code));
        assert_eq!(output.stdout, run_on(&scratch.join("problem.json")).stdout);
    }
    std::fs::remove_dir_all(&scratch).unwrap();
}

#[test]
fn the_order_search_routes_the_ota_in_its_committed_order() {
    let (problem, plan, placement) = ota_case(Some(120));
    let report = solve_with(&problem, &plan, &placement);
    assert_eq!(complete(&report).len(), 4);
    let search = report.order_search.as_ref().unwrap();
    assert_eq!(search.end, OrderSearchEnd::Routed);
    assert_eq!(search.max_attempts, 120);
    assert!((2..=24).contains(&search.attempts), "{search:?}");
    assert_eq!(
        search.order.as_deref(),
        Some(
            &complete(&report)
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()[..]
        )
    );
    assert_replays(&problem, &plan, &placement, &report);
    assert_eq!(report, solve_with(&problem, &plan, &placement));
}

#[test]
fn an_exhausted_order_search_counts_its_attempts_and_keeps_the_first_cause() {
    let (problem, plan, placement) = ota_case(Some(1));
    let report = solve_with(&problem, &plan, &placement);
    assert_eq!(
        serde_json::to_value(&report).unwrap()["order_search"],
        json!({"max_attempts": 1, "attempts": 1, "end": "attempt_limit"})
    );
    let (problem_off, _, _) = ota_case(None);
    assert_eq!(
        report.outcome,
        solve_with(&problem_off, &plan, &placement).outcome
    );
    let bytes = |r: &RouteReport| serde_json::to_string(r).unwrap();
    assert_eq!(
        bytes(&report),
        bytes(&solve_with(&problem, &plan, &placement))
    );
}

#[test]
fn an_order_search_that_fails_every_order_says_so() {
    let (mut problem, plan, placement) = unpaired_case();
    problem["routing"]["max_order_attempts"] = json!(120);
    // Over the second pin of `z`: no order can reach it.
    problem["keep_outs"] =
        json!([{"id": "k", "rect": {"x0": 240, "y0": 160, "x1": 260, "y1": 180}}]);
    let report = solve_with(&problem, &plan, &placement);
    let search = report.order_search.as_ref().unwrap();
    assert_eq!(search.end, OrderSearchEnd::AllOrdersFailed);
    assert!(search.attempts <= 6, "{search:?}");
    assert_eq!(search.order, None);
    assert_eq!(report.outcome.status(), RouteStatus::Failed);
}

#[test]
fn the_order_search_limit_is_validated() {
    let (problem, plan, placement) = ota_case(None);
    let error = |edit: &dyn Fn(&mut Json)| {
        let mut problem = problem.clone();
        edit(&mut problem["routing"]);
        Problem::from_json(&problem.to_string())
            .and_then(|p| {
                let plan = LayoutPlan::from_json(&plan.to_string())?;
                route(&p, &plan, &typed_placement(&placement))
            })
            .unwrap_err()
            .to_string()
    };
    for bad in [0, 1025] {
        assert_eq!(
            error(&|r| r["max_order_attempts"] = json!(bad)),
            "problem: routing.max_order_attempts: must be from 1 to 1024"
        );
    }
    assert!(error(&|r| r["max_order_attempts"] = Json::Null).contains("max_order_attempts"));
    assert_eq!(
        error(&|r| {
            r["max_order_attempts"] = json!(2);
            r["route_unpaired"] = json!(false);
        }),
        "problem: routing.max_order_attempts: needs routing.route_unpaired"
    );
}

/// A congested strip, 10 columns by 4 rows of nodes, from a fixed generator:
/// five unpaired two-pin nets, two keep-outs and, when `paired`, a pair that
/// mirrors about the middle. Odd seeds route on pin tracks.
fn congested_case(seed: u64, paired: bool) -> (Json, Json, Json) {
    let mut state = seed;
    let mut below = |n: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) % n
    };
    let mut taken: Vec<(u64, u64)> = Vec::new();
    let mut free = |columns: u64| loop {
        let node = (below(columns), below(4));
        if !taken.contains(&node) {
            taken.push(node);
            // The mirror image is spoken for too.
            taken.push((9 - node.0, node.1));
            break node;
        }
    };
    let mut pins = Vec::new();
    let mut nets = Vec::new();
    let mut add = |name: &str, ends: [(u64, u64); 2]| {
        let ends: Vec<Json> = ends
            .iter()
            .map(|(i, j)| {
                let pin = format!("p{}", pins.len());
                pins.push(json!({
                    "name": pin, "x": 10 + 20 * i, "y": 10 + 20 * j, "layer": "m1"
                }));
                json!({"block": "a", "pin": pin})
            })
            .collect();
        nets.push(json!({"name": name, "pins": ends}));
    };
    let mut pairs = Vec::new();
    if paired {
        let [s, t] = [free(5), free(5)];
        add("l", [s, t]);
        add("r", [(9 - s.0, s.1), (9 - t.0, t.1)]);
        pairs.push(json!({"a": "l", "b": "r", "axis": "diff"}));
    }
    for name in ["u0", "u1", "u2", "u3", "u4"] {
        add(name, [free(10), free(10)]);
    }
    let keep_outs: Vec<Json> = (0..2)
        .map(|k| {
            let (i, j) = free(10);
            let (x, y) = (20 * i, 20 * j);
            json!({"id": format!("k{k}"), "rect": {"x0": x, "y0": y, "x1": x + 20, "y1": y + 20}})
        })
        .collect();
    let mut routing = CANVAS_ROUTING(&pairs);
    routing["route_unpaired"] = json!(true);
    routing["grid"]["pin_tracks"] = json!(seed % 2 == 1);
    let (problem, plan) = small(
        vec![json!({
            "id": "a", "bbox": {"x0": 0, "y0": 0, "x1": 200, "y1": 80},
            "obstructs": [], "pins": pins
        })],
        json!({
            "symmetry_axes": [{"id": "diff", "axis": "vertical", "self_symmetric": ["a"]}],
            "outline": {"x0": 0, "y0": 0, "x1": 200, "y1": 80},
            "keep_outs": keep_outs, "nets": nets, "routing": routing
        }),
    );
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": [{"id": "a", "x": 0, "y": 0}],
        "axes": [{"id": "diff", "twice_position": 200}]
    });
    (problem, plan, placement)
}

fn permutations(names: &[String]) -> Vec<Vec<String>> {
    if names.is_empty() {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for (k, first) in names.iter().enumerate() {
        let mut rest = names.to_vec();
        rest.remove(k);
        for mut tail in permutations(&rest) {
            tail.insert(0, first.clone());
            all.push(tail);
        }
    }
    all
}

/// Five unpaired nets: the search against the router without it on all 120
/// orders.
#[test]
fn the_order_search_finds_a_route_whenever_some_order_has_one() {
    let names = ["u0", "u1", "u2", "u3", "u4"].map(String::from);
    let orders = permutations(&names);
    assert_eq!(orders.len(), 120);
    let (mut retried, mut hopeless) = (0, 0);
    for seed in 0..60 {
        let (mut problem, plan, placement) = congested_case(seed, false);
        let possible = orders
            .iter()
            .any(|order| clean(&solve_with(&reordered(&problem, order), &plan, &placement)));
        problem["routing"]["max_order_attempts"] = json!(120);
        let report = solve_with(&problem, &plan, &placement);
        let search = report.order_search.clone().unwrap();
        assert_eq!(clean(&report), possible, "seed {seed}: {search:?}");
        assert!((1..=120).contains(&search.attempts), "seed {seed}");
        if !possible {
            hopeless += 1;
            assert_eq!(search.end, OrderSearchEnd::AllOrdersFailed, "seed {seed}");
        } else {
            assert_replays(&problem, &plan, &placement, &report);
            retried += usize::from(search.attempts > 1);
        }
        // One attempt fewer than it took is reported as the limit.
        if search.attempts > 1 {
            let limit = search.attempts - 1;
            problem["routing"]["max_order_attempts"] = json!(limit);
            let short = solve_with(&problem, &plan, &placement);
            let cut = short.order_search.clone().unwrap();
            assert_eq!(cut.end, OrderSearchEnd::AttemptLimit, "seed {seed}");
            assert_eq!((cut.attempts, cut.max_attempts), (limit, limit));
            assert_eq!(short, solve_with(&problem, &plan, &placement));
        }
    }
    // The cases are hard enough to test both ends.
    assert!(retried >= 5 && hopeless >= 1, "{retried} {hopeless}");
}

#[test]
fn a_retry_leaves_the_mirrored_pair_as_it_was() {
    let mut mixed = 0;
    for seed in 0..60 {
        let (mut problem, plan, placement) = congested_case(seed, true);
        problem["routing"]["max_order_attempts"] = json!(120);
        let report = solve_with(&problem, &plan, &placement);
        let Some(search) = report.order_search.clone() else {
            continue;
        };
        if search.attempts == 1 || !clean(&report) {
            continue;
        }
        let (routes, _, pairs) = routed(&report);
        if !pairs[0].mirrored {
            continue;
        }
        mixed += 1;
        assert_eq!(pairs[0].resistance_mismatch_uohm, 0);
        assert_replays(&problem, &plan, &placement, &report);
        // The pair routed with nothing after it.
        let routing = problem["routing"].as_object_mut().unwrap();
        routing.remove("max_order_attempts");
        routing["route_unpaired"] = json!(false);
        let alone = solve_with(&problem, &plan, &placement);
        let (first, _, _) = routed(&alone);
        assert_eq!(routes.nets[..2], first.nets[..]);
    }
    assert!(mixed >= 1);
}
