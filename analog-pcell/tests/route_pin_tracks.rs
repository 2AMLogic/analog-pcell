//! `routing.grid.pin_tracks`: the pin-aligned non-uniform track grid.
//!
//! The same-net rules are judged here by rasterising each net's geometry,
//! independently of both the router and the route checker.

use analog_pcell::{
    check_routes, route, Defect, InputError, LayoutPlan, Placement, Problem, Route, RouteCause,
    RouteCheckReport, RouteOutcome, RouteReport, Routes, Segment, ROUTES_SCHEMA,
};
use serde_json::{json, Value as Json};

struct Case {
    problem: Json,
    placement: Json,
}

fn inputs(case: &Case) -> (Problem, LayoutPlan, Placement) {
    let ids: Vec<Json> = case.problem["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| json!({"id": b["id"]}))
        .collect();
    let show = |e: InputError| e.to_string();
    (
        Problem::from_json(&case.problem.to_string())
            .map_err(show)
            .unwrap(),
        LayoutPlan::from_json(&json!({"device_groups": ids}).to_string())
            .map_err(show)
            .unwrap(),
        Placement::from_json(&case.placement.to_string())
            .map_err(show)
            .unwrap(),
    )
}

fn try_solve(case: &Case) -> Result<RouteReport, String> {
    let (problem, plan, placement) = inputs(case);
    route(&problem, &plan, &placement).map_err(|e| e.to_string())
}

fn solve(case: &Case) -> RouteReport {
    try_solve(case).unwrap()
}

fn routed(report: &RouteReport) -> (&Routes, &RouteCheckReport) {
    match &report.outcome {
        RouteOutcome::Routed { routes, check, .. } => (routes, check),
        other => panic!("{other:?}"),
    }
}

fn mirrored_pairs(report: &RouteReport) -> Vec<(bool, u128)> {
    match &report.outcome {
        RouteOutcome::Routed { pairs, .. } => pairs
            .iter()
            .map(|p| (p.mirrored, p.resistance_mismatch_uohm))
            .collect(),
        other => panic!("{other:?}"),
    }
}

fn net<'a>(routes: &'a Routes, name: &str) -> &'a Route {
    routes.nets.iter().find(|r| r.name == name).unwrap()
}

fn assert_clean(case: &Case, report: &RouteReport) {
    let (routes, check) = routed(report);
    assert!(check.satisfied, "{check:?}");
    assert_eq!(check.defect_count, 0);
    for r in &routes.nets {
        assert_eq!(same_net_breaches(case, r), Vec::<String>::new(), "{r:?}");
    }
}

/// Every pin of the net as `(layer, x, y)`; blocks are never turned here
/// but by `mirror_x`.
fn pins_of(case: &Case, name: &str) -> Vec<(String, i64, i64)> {
    let nets = case.problem["nets"].as_array().unwrap();
    let net = nets.iter().find(|n| n["name"] == name).unwrap();
    net["pins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let by_id = |list: &Json, id: &Json| {
                list.as_array()
                    .unwrap()
                    .iter()
                    .find(|b| b["id"] == *id)
                    .unwrap()
                    .clone()
            };
            let block = by_id(&case.problem["blocks"], &p["block"]);
            let at = by_id(&case.placement["blocks"], &p["block"]);
            let pin = block["pins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|q| q["name"] == p["pin"])
                .unwrap();
            let int = |v: &Json| v.as_i64().unwrap();
            let sign = if at["orientation"] == "mirror_x" {
                -1
            } else {
                1
            };
            (
                pin["layer"].as_str().unwrap().to_owned(),
                int(&at["x"]) + sign * int(&pin["x"]),
                int(&at["y"]) + int(&pin["y"]),
            )
        })
        .collect()
}

/// Gaps inside one net narrower than the layer's spacing, and via rows that
/// partly overlap. Coordinates are doubled.
fn same_net_breaches(case: &Case, route: &Route) -> Vec<String> {
    let mut breaches = Vec::new();
    let routing = &case.problem["routing"];
    let size = routing["via"]["size"].as_i64().unwrap();
    let vias: Vec<[i64; 4]> = route
        .vias
        .iter()
        .map(|v| {
            let half = size * v.count as i64;
            [
                2 * v.x - half,
                2 * v.y - size,
                2 * v.x + half,
                2 * v.y + size,
            ]
        })
        .collect();
    for (i, a) in vias.iter().enumerate() {
        for b in &vias[..i] {
            if a != b && a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3] {
                breaches.push(format!("vias {a:?} {b:?} partly overlap"));
            }
        }
    }
    for layer in routing["layers"].as_array().unwrap() {
        let id = layer["id"].as_str().unwrap();
        let width = layer["width"].as_i64().unwrap();
        let near = 2 * layer["spacing"].as_i64().unwrap();
        // `true` marks drawn metal, `false` a pin.
        let mut rects: Vec<([i64; 4], bool)> = pins_of(case, &route.name)
            .into_iter()
            .filter(|p| p.0 == id)
            .map(|(_, x, y)| {
                let r = [2 * x - width, 2 * y - width, 2 * x + width, 2 * y + width];
                (r, false)
            })
            .collect();
        rects.extend(vias.iter().map(|&r| (r, true)));
        for s in route.segments.iter().filter(|s| s.layer == id) {
            let w = s.width.unwrap_or(width);
            let r = if s.y0 == s.y1 {
                [2 * s.x0, 2 * s.y0 - w, 2 * s.x1, 2 * s.y0 + w]
            } else {
                [2 * s.x0 - w, 2 * s.y0, 2 * s.x0 + w, 2 * s.y1]
            };
            rects.push((r, true));
        }
        raster(&rects, near, id, &mut breaches);
    }
    breaches
}

/// Looks for narrow gaps in the union of `rects` cell by cell.
fn raster(rects: &[([i64; 4], bool)], near: i64, layer: &str, breaches: &mut Vec<String>) {
    let cuts = |a: usize, b: usize| {
        let mut c: Vec<i64> = rects.iter().flat_map(|r| [r.0[a], r.0[b]]).collect();
        c.sort_unstable();
        c.dedup();
        c
    };
    let (xs, ys) = (cuts(0, 2), cuts(1, 3));
    if xs.is_empty() {
        return;
    }
    // Cell (i, j), with a border of empty cells: 0 empty, 1 pin, 2 drawn.
    let (w, h) = (xs.len() + 1, ys.len() + 1);
    let mut cell = vec![0u8; w * h];
    for &(r, drawn) in rects {
        let at = |c: &[i64], v: i64| c.binary_search(&v).unwrap() + 1;
        for j in at(&ys, r[1])..at(&ys, r[3]) {
            for i in at(&xs, r[0])..at(&xs, r[2]) {
                let v = &mut cell[j * w + i];
                *v = (*v).max(1 + u8::from(drawn));
            }
        }
    }
    let get = |i: usize, j: usize| cell[j * w + i];
    // Runs of empty cells between metal, along rows and then columns.
    for flip in [false, true] {
        let (along, across, c) = if flip { (h, w, &ys) } else { (w, h, &xs) };
        for q in 1..across {
            let read = |p: usize| if flip { get(q, p) } else { get(p, q) };
            let mut last: Option<usize> = None;
            for p in 1..along {
                if read(p) == 0 {
                    continue;
                }
                if let Some(l) = last {
                    if l + 1 < p && c[p - 1] - c[l] < near && read(l).max(read(p)) == 2 {
                        breaches.push(format!("{layer}: gap before {} in line {q}", c[p - 1]));
                    }
                }
                last = Some(p);
            }
        }
    }
    // Facing convex corners with nothing between them.
    let mut corners = Vec::new();
    for (j, &y) in ys.iter().enumerate() {
        for (i, &x) in xs.iter().enumerate() {
            let around = [get(i, j), get(i + 1, j), get(i, j + 1), get(i + 1, j + 1)];
            let filled: Vec<usize> = (0..4).filter(|&k| around[k] != 0).collect();
            if near > 0 && (filled == [0, 3] || filled == [1, 2]) {
                if around.contains(&2) {
                    breaches.push(format!("{layer}: point contact at {x} {y}"));
                }
            } else if filled.len() == 1 {
                corners.push((i, j, filled[0], around[filled[0]]));
            }
        }
    }
    for &(i, j, k, a) in &corners {
        for &(m, n, l, b) in &corners {
            // South-west metal faces north-east, south-east faces north-west.
            let facing =
                (k == 0 && l == 3 && m > i && n > j) || (k == 1 && l == 2 && m < i && n > j);
            if facing
                && a.max(b) == 2
                && (xs[m] - xs[i]).abs() < near
                && ys[n] - ys[j] < near
                && (j + 1..=n).all(|q| (i.min(m) + 1..=i.max(m)).all(|p| get(p, q) == 0))
            {
                breaches.push(format!("{layer}: corners {} {} face", xs[i], ys[j]));
            }
        }
    }
}

fn block(id: &str, bbox: [i64; 4], obstructs: &[&str], pins: &[(&str, i64, i64)]) -> Json {
    let pins: Vec<Json> = pins
        .iter()
        .map(|&(name, x, y)| json!({"name": name, "x": x, "y": y, "layer": "m1"}))
        .collect();
    json!({
        "id": id, "bbox": {"x0": bbox[0], "y0": bbox[1], "x1": bbox[2], "y1": bbox[3]},
        "obstructs": obstructs, "pins": pins
    })
}

fn at(id: &str, x: i64, y: i64, orientation: &str) -> Json {
    json!({"id": id, "x": x, "y": y, "orientation": orientation})
}

fn pins(list: &[(&str, &str)]) -> Vec<Json> {
    list.iter()
        .map(|(b, p)| json!({"block": b, "pin": p}))
        .collect()
}

/// Width 10 and spacing 10 on a 20 dbu lattice with pin tracks.
fn routing(pairs: Json) -> Json {
    json!({
        "layers": [
            {"id": "m1", "width": 10, "spacing": 10, "sheet_resistance": 100},
            {"id": "m2", "width": 10, "spacing": 10, "sheet_resistance": 100}
        ],
        "via": {"size": 10, "resistance": 1000},
        "grid": {"pitch": 20, "x": 0, "y": 0, "pin_tracks": true},
        "pairs": pairs
    })
}

/// Gives every symmetry axis the block it must constrain: a self-symmetric
/// one of no consequence, centred on the axis.
fn anchored(mut case: Case) -> Case {
    let count = case.problem["symmetry_axes"].as_array().unwrap().len();
    for k in 0..count {
        let axis = &case.placement["axes"][k];
        let id = format!("anchor_{}", axis["id"].as_str().unwrap());
        let twice = axis["twice_position"].as_i64().unwrap();
        let x1 = if twice % 2 == 0 { 1 } else { 2 };
        let x0 = x1 - 2 + twice % 2;
        case.problem["blocks"]
            .as_array_mut()
            .unwrap()
            .push(block(&id, [x0, -1, x1, 1], &[], &[]));
        case.placement["blocks"].as_array_mut().unwrap().push(at(
            &id,
            twice.div_euclid(2) - (x0 + x1).div_euclid(2),
            -5,
            "none",
        ));
        case.problem["symmetry_axes"][k]["self_symmetric"] = json!([id]);
    }
    case
}

/// Pins `W` = 1.0 µm devices give: the gate 1260 dbu above source and drain,
/// which share no square lattice coarser than 5 dbu with their offsets.
fn wide_devices() -> Case {
    let device = |id: &str| {
        json!({
            "id": id, "bbox": {"x0": -125, "y0": -150, "x1": 1215, "y1": 1970},
            "obstructs": ["li1"],
            "pins": [
                {"name": "U0_S", "x": 210, "y": 500, "layer": "li1"},
                {"name": "U0_D", "x": 880, "y": 500, "layer": "li1"},
                {"name": "U0_G", "x": 545, "y": 1760, "layer": "li1"}
            ]
        })
    };
    let net = |name: &str, list: &[(&str, &str)]| json!({"name": name, "pins": pins(list)});
    Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": [device("t1"), device("m1"), device("m2"), device("t2")],
            "symmetry_axes": [{"id": "diff", "axis": "vertical",
                "pairs": [{"a": "m1", "b": "m2"}, {"a": "t1", "b": "t2"}]}],
            "outline": {"x0": -2000, "y0": -2500, "x1": 5370, "y1": 500},
            "nets": [
                net("TAILP", &[("m1", "U0_D"), ("t1", "U0_S")]),
                net("TAILN", &[("m2", "U0_D"), ("t2", "U0_S")]),
                net("VBIAS", &[("t1", "U0_G"), ("t2", "U0_G")]),
                net("VSS", &[("t1", "U0_D"), ("t2", "U0_D")])
            ],
            "routing": {
                "layers": [
                    {"id": "li1", "width": 170, "spacing": 160, "sheet_resistance": 125},
                    {"id": "met1", "width": 170, "spacing": 140, "sheet_resistance": 125}
                ],
                "via": {"size": 170, "resistance": 9500},
                "grid": {"pitch": 335, "x": 10, "y": 70, "pin_tracks": true},
                "pairs": [
                    {"a": "VBIAS", "b": "VSS", "axis": "diff"},
                    {"a": "TAILP", "b": "TAILN", "axis": "diff"}
                ]
            }
        }),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [
                at("m1", -1875, -2200, "none"), at("t1", 135, -2200, "none"),
                at("t2", 3235, -2200, "mirror_x"), at("m2", 5245, -2200, "mirror_x")
            ],
            "axes": [{"id": "diff", "twice_position": 3370}]
        }),
    }
}

#[test]
fn one_micron_device_ports_route_clean() {
    let case = wide_devices();
    let report = solve(&case);
    assert_clean(&case, &report);
    assert!(mirrored_pairs(&report)[1].0);

    // Without pin tracks a pin is off the lattice.
    let mut off = wide_devices();
    off.problem["routing"]["grid"]["pin_tracks"] = json!(false);
    let error = try_solve(&off).unwrap_err();
    assert!(error.contains("not a routing grid node"), "{error}");
}

/// A mirrored pair above one self-symmetric tail. The pair's pins are at
/// x = 63 and 137 and the tail's at 87 and 113: 3, 3, 7 and 7 dbu off the
/// 20 dbu lattice.
fn two_rows() -> Case {
    Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": [
                block("m1", [0, 0, 30, 30], &["m1"], &[("s", 23, 7)]),
                block("m2", [0, 0, 30, 30], &["m1"], &[("s", 23, 7)]),
                block("tail", [0, 0, 60, 30], &["m1"], &[("dl", 17, 23), ("dr", 43, 23)])
            ],
            "symmetry_axes": [{"id": "diff", "axis": "vertical",
                "pairs": [{"a": "m1", "b": "m2"}], "self_symmetric": ["tail"]}],
            "outline": {"x0": 0, "y0": 0, "x1": 200, "y1": 200},
            "nets": [
                {"name": "p", "pins": pins(&[("m1", "s"), ("tail", "dl")])},
                {"name": "n", "pins": pins(&[("m2", "s"), ("tail", "dr")])}
            ],
            "routing": routing(json!([{"a": "p", "b": "n", "axis": "diff"}]))
        }),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [at("m1", 40, 110, "none"), at("m2", 160, 110, "mirror_x"),
                       at("tail", 70, 30, "none")],
            "axes": [{"id": "diff", "twice_position": 200}]
        }),
    }
}

#[test]
fn a_pair_above_a_self_symmetric_tail_mirrors_exactly() {
    let case = two_rows();
    let report = solve(&case);
    assert_clean(&case, &report);
    assert_eq!(mirrored_pairs(&report), [(true, 0)]);
}

#[test]
fn repeated_runs_give_the_same_bytes() {
    for case in [wide_devices(), two_rows()] {
        let bytes = || serde_json::to_vec(&solve(&case)).unwrap();
        assert_eq!(bytes(), bytes());
    }
}

/// Two nets of two pins running along x, `apart` dbu from each other. Net
/// `u` is pinned at x = 0 and 180, net `v` beyond both, so that `v`'s straight
/// track passes all of `u`'s.
fn parallel(apart: i64, widths: [i64; 2], spacing: i64) -> Case {
    let pin = |id: &str| block(id, [-1, -1, 1, 1], &[], &[("p", 0, 0)]);
    let mut case = Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": [pin("a"), pin("b"), pin("c"), pin("d")],
            "symmetry_axes": [{"id": "x", "axis": "vertical", "self_symmetric": []}],
            "outline": {"x0": -60, "y0": -60, "x1": 260, "y1": 200},
            "nets": [
                {"name": "u", "current": widths[0], "pins": pins(&[("a", "p"), ("b", "p")])},
                {"name": "v", "current": widths[1], "pins": pins(&[("c", "p"), ("d", "p")])}
            ],
            "routing": routing(json!([{"a": "u", "b": "v", "axis": "x"}]))
        }),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [at("a", 0, 60, "none"), at("b", 180, 60, "none"),
                       at("c", -30, 60 + apart, "none"), at("d", 210, 60 + apart, "none")],
            "axes": [{"id": "x", "twice_position": 180}]
        }),
    };
    // A current of one per database unit of width; `u` is pair-sized with
    // `v`, so the two are declared in separate pairs.
    let routing = &mut case.problem["routing"];
    for layer in routing["layers"].as_array_mut().unwrap() {
        layer["max_current_per_width"] = json!(1);
        layer["spacing"] = json!(spacing);
    }
    routing["via"]["max_current"] = json!(1000);
    routing["grid"]["pitch"] = json!(80);
    case
}

/// Four pins on one row. The inner pins have exactly 10 dbu clearance,
/// while a 30-dbu wire can end at either pin without projecting past it.
fn facing_ends(mirrored: bool) -> Case {
    let mut case = parallel(0, [30, 30], 10);
    case.problem["outline"]["x0"] = json!(-140);
    case.problem["routing"]["grid"]["pitch"] = json!(40);
    case.placement["axes"][0]["twice_position"] = json!(0);
    for (b, x) in case.placement["blocks"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip([-100, -10, 10, if mirrored { 100 } else { 110 }])
    {
        b["x"] = json!(x);
        b["y"] = json!(0);
    }
    anchored(case)
}

#[test]
fn wide_facing_ends_clear_the_partner_pins() {
    for mirrored in [true, false] {
        let case = facing_ends(mirrored);
        let report = solve(&case);
        assert_clean(&case, &report);
        assert_eq!(mirrored_pairs(&report)[0].0, mirrored);
        let routes = routed(&report).0;
        for (name, x0, x1) in [
            ("u", -100, -10),
            ("v", 10, if mirrored { 100 } else { 110 }),
        ] {
            let r = net(routes, name);
            assert!(r.vias.is_empty());
            assert_eq!(r.segments.len(), 1);
            let s = &r.segments[0];
            assert_eq!(
                (s.layer.as_str(), s.x0, s.y0, s.x1, s.y1, s.width),
                ("m1", x0, 0, x1, 0, Some(30))
            );
        }
    }
}

#[test]
fn facing_pin_vias_use_the_drawn_row_on_both_layers() {
    for mirrored in [true, false] {
        let mut case = facing_ends(mirrored);
        // The first net can only reach its inner pin by a via. On the
        // far side the only m2 obstacle to that via is the partner pin.
        case.problem["blocks"][1]["obstructs"] = json!(["m2"]);
        for i in [1, 2] {
            case.problem["blocks"][i]["pins"][0]["layer"] = json!("m2");
        }
        let report = solve(&case);
        assert_clean(&case, &report);
        assert_eq!(mirrored_pairs(&report)[0].0, mirrored);
        for (name, x) in [("u", -10), ("v", 10)] {
            let r = net(routed(&report).0, name);
            assert_eq!(r.vias.len(), 1);
            assert_eq!((r.vias[0].x, r.vias[0].y, r.vias[0].count), (x, 0, 1));
        }

        // A row of three 10-dbu vias reaches the other pin's edge on m2.
        case.problem["routing"]["via"]["max_current"] = json!(10);
        let report = solve(&case);
        assert!(
            matches!(report.outcome, RouteOutcome::Failed {
            cause: RouteCause::NoRoute { ref net, .. }
        } if net == "u"),
            "{report:?}"
        );

        // Across a horizontal axis, the same rows face along their short
        // dimension. Both fit again with exactly 10 dbu of clearance.
        case.problem["symmetry_axes"][0]["axis"] = json!("horizontal");
        case.problem["outline"]["y0"] = json!(-140);
        for block in case.placement["blocks"].as_array_mut().unwrap() {
            let x = block["x"].clone();
            block["x"] = block["y"].clone();
            block["y"] = x;
        }
        let report = solve(&case);
        assert_clean(&case, &report);
        assert_eq!(mirrored_pairs(&report)[0].0, mirrored);
        for (name, y) in [("u", -10), ("v", 10)] {
            let vias = &net(routed(&report).0, name).vias;
            assert_eq!(vias.len(), 1);
            assert_eq!((vias[0].x, vias[0].y, vias[0].count), (0, y, 3));
        }
    }
}

/// Whether the net has one straight wire on `m1` from pin to pin at `y`.
fn runs_straight(route: &Route, y: i64) -> bool {
    route.vias.is_empty() && route.segments.iter().all(|s| (s.y0, s.y1) == (y, y))
}

/// `parallel`, with each net in a pair of its own so the widths differ. The
/// partners are far away.
fn unequal(apart: i64, widths: [i64; 2], spacing: i64) -> Case {
    let mut case = parallel(apart, widths, spacing);
    let problem = &mut case.problem;
    for (id, x) in [("e", 0), ("f", 180), ("g", 0), ("h", 180)] {
        problem["blocks"].as_array_mut().unwrap().push(block(
            id,
            [-1, -1, 1, 1],
            &[],
            &[("p", 0, 0)],
        ));
        let y = if id < "g" { 140 } else { 180 };
        case.placement["blocks"]
            .as_array_mut()
            .unwrap()
            .push(at(id, x, y, "none"));
    }
    let nets = problem["nets"].as_array_mut().unwrap();
    nets.push(json!({"name": "u2", "pins": pins(&[("e", "p"), ("f", "p")])}));
    nets.push(json!({"name": "v2", "pins": pins(&[("g", "p"), ("h", "p")])}));
    problem["routing"]["pairs"] = json!([
        {"a": "u", "b": "u2", "axis": "x"}, {"a": "v", "b": "v2", "axis": "x"}
    ]);
    anchored(case)
}

#[test]
fn a_second_net_keeps_clear_of_the_first_by_both_widths() {
    // (width_u + width_v) / 2 + spacing is 30, 30, then 10 with no spacing,
    // where 10 apart would share an edge and 8 would overlap.
    for (apart, widths, spacing) in [
        (25, [30, 10], 10),
        (25, [10, 30], 10),
        (10, [10, 10], 0),
        (8, [10, 10], 0),
    ] {
        let case = unequal(apart, widths, spacing);
        let report = solve(&case);
        assert_clean(&case, &report);
        let routes = routed(&report).0;
        assert!(runs_straight(net(routes, "u"), 60), "{apart} {widths:?}");
        assert!(
            !runs_straight(net(routes, "v"), 60 + apart),
            "{apart} {widths:?}"
        );
    }
    // Far enough apart, both run straight.
    let case = unequal(30, [30, 10], 10);
    let report = solve(&case);
    assert_clean(&case, &report);
    assert!(runs_straight(net(routed(&report).0, "v"), 90));
}

#[test]
fn a_boxed_in_second_net_has_no_route() {
    let mut case = unequal(25, [30, 10], 10);
    // Keep-outs leave `v` only the band by its own track, and a block that
    // draws on `m2` closes the layer above the wide `u`.
    case.problem["keep_outs"] = json!([
        {"id": "lid", "rect": {"x0": -60, "y0": 91, "x1": 260, "y1": 100}},
        {"id": "floor", "rect": {"x0": -60, "y0": 30, "x1": -10, "y1": 44}}
    ]);
    case.problem["blocks"].as_array_mut().unwrap().push(block(
        "roof",
        [-10, 20, 190, 91],
        &["m2"],
        &[],
    ));
    case.placement["blocks"]
        .as_array_mut()
        .unwrap()
        .push(at("roof", 0, 0, "none"));
    let report = solve(&case);
    match &report.outcome {
        RouteOutcome::Failed {
            cause: RouteCause::NoRoute { net, .. },
        } => assert_eq!(net, "v"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_cheaper_path_is_chosen_by_length_not_by_steps() {
    // From (0, 0) to (100, 0) a keep-out bars the straight track. Above, the
    // way round climbs 28; below, 60. Pin tracks between split the upper way
    // into five short steps and leave the lower three long ones.
    let pin = |id: &str, y: i64| block(id, [-1, -1, 1, 1], &[], &[("p", 0, y)]);
    let mut blocks = vec![pin("a", 0), pin("b", 0)];
    let mut places = vec![at("a", 0, 0, "none"), at("b", 100, 0, "none")];
    let mut nets = vec![json!({"name": "u", "pins": pins(&[("a", "p"), ("b", "p")])})];
    // Unrouted pins that only add rows, between the net and the upper way.
    for k in 0..5 {
        let (one, two) = (format!("t{k}"), format!("s{k}"));
        blocks.push(pin(&one, 0));
        blocks.push(pin(&two, 0));
        places.push(at(&one, 140, 7 + 7 * k, "none"));
        places.push(at(&two, 170, 7 + 7 * k, "none"));
        nets.push(
            json!({"name": format!("x{k}"), "pins": pins(&[(one.as_str(), "p"), (two.as_str(), "p")])}),
        );
    }
    blocks.push(pin("c", 0));
    blocks.push(pin("d", 0));
    places.push(at("c", -20, 100, "none"));
    places.push(at("d", -20, 130, "none"));
    nets.push(json!({"name": "w", "pins": pins(&[("c", "p"), ("d", "p")])}));
    let case = anchored(Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": blocks,
            "symmetry_axes": [{"id": "x", "axis": "vertical", "self_symmetric": []}],
            "outline": {"x0": -45, "y0": -65, "x1": 185, "y1": 160},
            "keep_outs": [{"id": "bar", "rect": {"x0": 40, "y0": -40, "x1": 60, "y1": 22}},
                          {"id": "west", "rect": {"x0": -45, "y0": 66, "x1": 185, "y1": 74}}],
            "nets": nets,
            "routing": routing(json!([{"a": "u", "b": "w", "axis": "x"}]))
        }),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": places, "axes": [{"id": "x", "twice_position": 100}]
        }),
    });
    let report = solve(&case);
    assert_clean(&case, &report);
    let RouteOutcome::Routed { nets, .. } = &report.outcome else {
        panic!()
    };
    // Up to the first row clear of the bar (y = 28), across and down:
    // 100 + 2 * 28 = 156 dbu at 100 mohm per square of width 10 is 1560 mohm.
    // The way below has fewer steps and is 220 dbu long.
    let routes = routed(&report).0;
    let u = net(routes, "u");
    assert!(u.vias.is_empty(), "{u:?}");
    let length: i64 = u.segments.iter().map(|s| s.x1 - s.x0 + s.y1 - s.y0).sum();
    assert_eq!(length, 156, "{u:?}");
    assert_eq!(nets[0].resistance_uohm, 1_560_000);
}

#[test]
fn too_many_nodes_after_augmentation_is_an_input_error() {
    // Reflecting about two axes half a unit apart closes into every x.
    let pin = |id: &str| block(id, [-1, -1, 1, 1], &[], &[("p", 0, 0)]);
    let ids = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let net = |name: &str, one: &str, two: &str| json!({"name": name, "pins": pins(&[(one, "p"), (two, "p")])});
    let case = anchored(Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": ids.map(pin),
            "symmetry_axes": [
                {"id": "l", "axis": "vertical"},
                {"id": "r", "axis": "vertical"}
            ],
            "outline": {"x0": 0, "y0": 0, "x1": 100000, "y1": 100},
            "nets": [net("u", "a", "b"), net("v", "c", "d"), net("w", "e", "f"), net("z", "g", "h")],
            "routing": routing(json!([
                {"a": "u", "b": "v", "axis": "l"}, {"a": "w", "b": "z", "axis": "r"}
            ]))
        }),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": (0..8).map(|k| at(ids[k], 20 + 20 * k as i64, 20, "none")).collect::<Vec<_>>(),
            "axes": [{"id": "l", "twice_position": 100000},
                     {"id": "r", "twice_position": 100001}]
        }),
    });
    let error = try_solve(&case).unwrap_err();
    assert!(
        error
            .starts_with("problem: routing.grid: the lattice and pin tracks hold more than 262144"),
        "{error}"
    );
    assert_eq!(try_solve(&case).unwrap_err(), error);
}

/// A linear congruential generator, so the cases are the same everywhere.
struct Random(u64);

impl Random {
    fn below(&mut self, n: i64) -> i64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n as u64) as i64
    }
}

/// Mirrored or independent nets of up to four pins, each pin a few dbu off a
/// coarse lattice, so that close tracks and short jogs are everywhere.
fn random_case(seed: u64) -> Case {
    let mut r = Random(seed);
    let mirror = seed.is_multiple_of(2);
    let (mut blocks, mut places, mut nets) = (Vec::new(), Vec::new(), Vec::new());
    // Sites 50 dbu apart keep pins of different nets legally spaced.
    let mut sites: Vec<(i64, i64)> = (0..4).flat_map(|i| (0..8).map(move |j| (i, j))).collect();
    let count = 2 + r.below(3);
    let names = ["a", "b", "c", "d"];
    for pair in 0..2 {
        let pins_each = 2 + r.below(count - 1);
        let mut lists = [Vec::new(), Vec::new()];
        for k in 0..pins_each {
            let (i, j) = sites.remove(r.below(sites.len() as i64) as usize);
            let (x, y) = (20 + 50 * i + r.below(13) - 6, 20 + 50 * j + r.below(13) - 6);
            for (side, list) in lists.iter_mut().enumerate() {
                let id = format!("{}{k}", names[2 * pair + side]);
                blocks.push(block(&id, [-1, -1, 1, 1], &[], &[("p", 0, 0)]));
                let (x, y) = match (side, mirror) {
                    (0, _) => (x, y),
                    (_, true) => (401 - x, y),
                    (_, false) => (401 - x + r.below(5), y),
                };
                places.push(at(&id, x, y, "none"));
                list.push(json!({"block": id, "pin": "p"}));
            }
        }
        for (side, list) in lists.into_iter().enumerate() {
            nets.push(json!({"name": names[2 * pair + side], "pins": list}));
        }
    }
    let mut routing = routing(json!([
        {"a": "a", "b": "b", "axis": "x"}, {"a": "c", "b": "d", "axis": "x"}
    ]));
    let spacing = [10, 0, 16][(seed % 3) as usize];
    for layer in routing["layers"].as_array_mut().unwrap() {
        layer["spacing"] = json!(spacing);
    }
    routing["grid"]["pitch"] = json!(27);
    anchored(Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": blocks,
            "symmetry_axes": [{"id": "x", "axis": "vertical", "self_symmetric": []}],
            "outline": {"x0": -10, "y0": -10, "x1": 411, "y1": 430},
            "nets": nets,
            "routing": routing
        }),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": places, "axes": [{"id": "x", "twice_position": 401}]
        }),
    })
}

#[test]
fn random_close_tracks_never_break_a_geometric_rule() {
    let (mut clean, mut mirrored) = (0, 0);
    for seed in 0..300 {
        let case = random_case(seed);
        let report = solve(&case);
        if let RouteOutcome::Routed { pairs, .. } = &report.outcome {
            assert_clean(&case, &report);
            clean += 1;
            mirrored += pairs.iter().filter(|p| p.mirrored).count();
        }
    }
    // The property must not hold for want of routes.
    assert!(clean > 200 && mirrored > 100, "{clean} {mirrored}");
}

#[test]
fn an_unpaired_net_of_another_width_is_drawn_and_kept_clear() {
    // `u` and `v` are pairs of their own with far partners; `w` is unpaired,
    // 30 wide, and routed after them, 25 above `u`.
    let mut case = unequal(100, [10, 10], 10);
    let problem = &mut case.problem;
    for (id, x) in [("i", 0), ("j", 180)] {
        problem["blocks"].as_array_mut().unwrap().push(block(
            id,
            [-1, -1, 1, 1],
            &[],
            &[("p", 0, 0)],
        ));
        case.placement["blocks"]
            .as_array_mut()
            .unwrap()
            .push(at(id, x, 85, "none"));
    }
    problem["nets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "w", "current": 30, "pins": pins(&[("i", "p"), ("j", "p")])}));
    for layer in problem["routing"]["layers"].as_array_mut().unwrap() {
        layer["max_current_per_width"] = json!(1);
    }
    problem["routing"]["via"]["max_current"] = json!(30);
    problem["routing"]["route_unpaired"] = json!(true);
    // A lattice row at y = 100 gives `w` somewhere to step to.
    problem["routing"]["grid"]["pitch"] = json!(50);
    // m2 is taken everywhere between the pins, so nothing crosses over.
    problem["blocks"].as_array_mut().unwrap().push(block(
        "lid",
        [-55, -55, 255, 195],
        &["m2"],
        &[],
    ));
    case.placement["blocks"]
        .as_array_mut()
        .unwrap()
        .push(at("lid", 0, 0, "none"));

    let report = solve(&case);
    assert_clean(&case, &report);
    let routes = routed(&report).0;
    assert!(runs_straight(net(routes, "u"), 60));
    let w = net(routes, "w");
    assert!(w.segments.iter().all(|s| s.width == Some(30)), "{w:?}");
    // The straight run is 5 short of `u`'s spacing, so `w` steps away from it.
    assert!(w.vias.is_empty() && !runs_straight(w, 85), "{w:?}");
    assert!(w.segments.iter().all(|s| s.y0 >= 85), "{w:?}");

    // Keep-outs close the detour on both sides, and `w` is boxed in.
    case.problem["keep_outs"] = json!([
        {"id": "below", "rect": {"x0": 20, "y0": -60, "x1": 160, "y1": 45}},
        {"id": "above", "rect": {"x0": 20, "y0": 101, "x1": 160, "y1": 120}},
    ]);
    let report = solve(&case);
    assert!(
        matches!(report.outcome, RouteOutcome::Failed {
            cause: RouteCause::NoRoute { ref net, .. }
        } if net == "w"),
        "{report:?}"
    );
}

#[test]
fn a_later_unpaired_net_keeps_clear_of_an_earlier_one() {
    // No pairs: `u`, then `v`, 25 apart where their widths need 30.
    let mut case = parallel(25, [30, 10], 10);
    case.problem["routing"]["pairs"] = json!([]);
    case.problem["routing"]["route_unpaired"] = json!(true);
    let case = anchored(case);
    let report = solve(&case);
    assert_clean(&case, &report);
    let routes = routed(&report).0;
    assert!(runs_straight(net(routes, "u"), 60));
    assert!(!runs_straight(net(routes, "v"), 85));
}

/// The route `c` of seed 4 as the router once drew it: a jog at (77, 378) on
/// the way from its pin (22, 373) to (81, 368), where the square its bend
/// fills touches the pin of `a` at (69, 368) along an edge.
fn jogged_c() -> Route {
    let wire = |x0: i64, y0: i64, x1: i64, y1: i64| Segment {
        layer: "m1".to_owned(),
        x0,
        y0,
        x1,
        y1,
        width: None,
    };
    Route {
        name: "c".to_owned(),
        segments: [
            wire(22, 373, 54, 373),
            wire(54, 373, 54, 405),
            wire(54, 405, 77, 405),
            wire(77, 378, 77, 405),
            wire(77, 378, 81, 378),
            wire(81, 368, 81, 378),
            wire(81, 368, 173, 368),
            wire(173, 351, 173, 368),
            wire(173, 351, 189, 351),
            wire(189, 16, 189, 351),
            wire(170, 16, 189, 16),
            wire(54, 225, 54, 373),
            wire(54, 225, 116, 225),
        ]
        .into_iter()
        .collect(),
        vias: Vec::new(),
    }
}

fn length(route: &Route) -> i64 {
    route
        .segments
        .iter()
        .map(|s| (s.x1 - s.x0).abs() + (s.y1 - s.y0).abs())
        .sum()
}

#[test]
fn a_bend_keeps_its_square_clear_of_another_net() {
    let case = random_case(4);
    let (problem, plan, placement) = inputs(&case);
    let report = route(&problem, &plan, &placement).unwrap();
    assert_clean(&case, &report);
    let (routes, _) = routed(&report);
    let c = net(routes, "c");
    let alone = |route: Route| {
        check_routes(
            &problem,
            &plan,
            &placement,
            &Routes {
                schema: ROUTES_SCHEMA.to_owned(),
                dbu_nm: 1,
                nets: vec![route],
            },
        )
        .unwrap()
    };
    // The jog is as short as the route taken instead, so the least-resistance
    // search still prefers it by node order; its bend is a short.
    assert_eq!(length(c), length(&jogged_c()));
    assert_eq!(
        alone(jogged_c()).defects,
        [Defect::Short {
            nets: vec!["a".to_owned(), "c".to_owned()],
            layer: "m1".to_owned(),
        }]
    );
    assert!(alone(c.clone()).satisfied, "{c:?}");
}
