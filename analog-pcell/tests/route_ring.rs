//! Routing and route checking through the openings of a guard ring.
//!
//! The ring is a 200 square frame with walls of 10, its lower-left placed at
//! (100, 0): it covers 100..300 by 0..200 and its cavity 110..290 by
//! 10..190. Wires, spacings and vias are 10 and the grid is 20, so a wire on
//! the track through the centre of an opening needs an opening of 30.

use std::path::Path;

use analog_pcell::{
    check, check_routes, compact_routes, emit, route, verify_compaction_routes, CompactError,
    CompactReport, ComposeSetup, EmitError, Fraction, LayoutPlan, Placement, Problem, RouteCause,
    RouteCompaction, RouteOutcome, RouteReport, Routes, Sense, Term, TermKind,
};
use serde_json::{json, Value as Json};

#[derive(Clone)]
struct Case {
    problem: Json,
    plan: Json,
    placement: Json,
}

impl Case {
    fn inputs(&self) -> (Problem, LayoutPlan, Placement) {
        (
            Problem::from_json(&self.problem.to_string()).unwrap(),
            LayoutPlan::from_json(&self.plan.to_string()).unwrap(),
            Placement::from_json(&self.placement.to_string()).unwrap(),
        )
    }

    fn route(&self) -> RouteReport {
        let (problem, plan, placement) = self.inputs();
        route(&problem, &plan, &placement).unwrap()
    }

    /// The defects of hand-drawn routes, opens aside.
    fn defects(&self, nets: Json) -> Vec<Json> {
        let (problem, plan, placement) = self.inputs();
        let routes = routes_of(nets);
        check_routes(&problem, &plan, &placement, &routes)
            .unwrap()
            .defects
            .iter()
            .map(|d| serde_json::to_value(d).unwrap())
            .filter(|d| d["kind"] != "open")
            .collect()
    }
}

fn routes_of(nets: Json) -> Routes {
    let document = json!({"schema": "analog-pcell.routes/1", "dbu_nm": 1, "nets": nets});
    Routes::from_json(&document.to_string()).unwrap()
}

fn obstructed(net: &str, layer: &str) -> Json {
    json!({"kind": "obstructed", "net": net, "block": "guard", "layer": layer})
}

/// A straight wire on `m1`.
fn wire(net: &str, (x0, y0): (i64, i64), (x1, y1): (i64, i64)) -> Json {
    json!([{"name": net, "segments": [{
        "layer": "m1", "x0": x0.min(x1), "y0": y0.min(y1), "x1": x0.max(x1), "y1": y0.max(y1)
    }]}])
}

/// A block of no area to speak of with one pin on `m1`, at its own origin.
fn dot(id: &str) -> Json {
    json!({
        "id": id, "bbox": {"x0": -1, "y0": -1, "x1": 1, "y1": 1}, "obstructs": [],
        "pins": [{"name": "p", "x": 0, "y": 0, "layer": "m1"}]
    })
}

fn opening(side: &str, start: i64, end: i64) -> Json {
    json!({"side": side, "start": start, "end": end})
}

/// The ring around the pins of `inside`, with the pins of `outside` free.
/// Each net is a name and two pin names.
fn case(
    openings: &[Json],
    inside: &[(&str, i64, i64)],
    outside: &[(&str, i64, i64)],
    nets: &[(&str, [&str; 2])],
) -> Case {
    let mut blocks = vec![json!({
        "id": "guard", "bbox": {"x0": 0, "y0": 0, "x1": 200, "y1": 200},
        "obstructs": ["m1", "m2"],
        "ring": {"wall": 10, "clearance": 0, "openings": openings}
    })];
    let mut places = vec![json!({"id": "guard", "x": 100, "y": 0})];
    for &(id, x, y) in inside.iter().chain(outside) {
        blocks.push(dot(id));
        places.push(json!({"id": id, "x": x, "y": y}));
    }
    let mut groups: Vec<Json> = blocks.iter().map(|b| json!({"id": b["id"]})).collect();
    groups[0]["encloses"] = inside.iter().map(|p| p.0).collect();
    let nets: Vec<Json> = nets
        .iter()
        .map(|(name, pins)| {
            json!({"name": name, "pins": [
                {"block": pins[0], "pin": "p"}, {"block": pins[1], "pin": "p"}
            ]})
        })
        .collect();
    let layer = |id: &str| json!({"id": id, "width": 10, "spacing": 10, "sheet_resistance": 100});
    Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": blocks,
            "outline": {"x0": 0, "y0": -100, "x1": 400, "y1": 300},
            "nets": nets,
            "routing": {
                "layers": [layer("m1"), layer("m2")],
                "via": {"size": 10, "resistance": 1000},
                "grid": {"pitch": 20, "x": 0, "y": 0},
                "route_unpaired": true
            }
        }),
        plan: json!({"device_groups": groups}),
        placement: json!({"schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": places}),
    }
}

fn routed(report: &RouteReport) -> &Routes {
    match &report.outcome {
        RouteOutcome::Routed { routes, check, .. } => {
            assert!(check.satisfied, "{check:?}");
            routes
        }
        other => panic!("{other:?}"),
    }
}

/// The net that failed and the rings the report names for it.
fn unrouted(report: &RouteReport) -> (&str, &[String], usize) {
    match &report.outcome {
        RouteOutcome::Failed {
            cause:
                RouteCause::NoRoute {
                    net,
                    rings,
                    ring_count,
                    ..
                },
        } => (net, rings, *ring_count),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_wall_and_orientation_passes_an_opening_that_just_fits() {
    // Placed side, the pin beyond it, and the opening's centre along it.
    let sides = [
        ("left", (40, 100), 100),
        ("right", (360, 100), 100),
        ("bottom", (200, -60), 200),
        ("top", (200, 260), 200),
    ];
    for orientation in ["none", "mirror_x", "mirror_y", "rotate_180"] {
        let flip_x = matches!(orientation, "mirror_x" | "rotate_180");
        let flip_y = matches!(orientation, "mirror_y" | "rotate_180");
        for (side, outer, centre) in sides {
            let upright = matches!(side, "left" | "right");
            let local_side = match (side, flip_x, flip_y) {
                ("left", true, _) => "right",
                ("right", true, _) => "left",
                ("bottom", _, true) => "top",
                ("top", _, true) => "bottom",
                _ => side,
            };
            // A placed span along the wall, in the ring's local frame.
            let local = |low: i64, high: i64| match (upright, flip_x, flip_y) {
                (true, _, true) => opening(local_side, 200 - high, 200 - low),
                (true, _, false) => opening(local_side, low, high),
                (false, true, _) => opening(local_side, 300 - high, 300 - low),
                (false, false, _) => opening(local_side, low - 100, high - 100),
            };
            let build = |low: i64, high: i64| {
                let mut case = case(
                    &[local(low, high)],
                    &[("in", 200, 100)],
                    &[("out", outer.0, outer.1)],
                    &[("n", ["out", "in"])],
                );
                case.placement["blocks"][0] = json!({
                    "id": "guard", "x": if flip_x { 300 } else { 100 },
                    "y": if flip_y { 200 } else { 0 }, "orientation": orientation
                });
                case
            };
            let name = format!("{side} wall, {orientation}");
            let straight = wire("n", outer, (200, 100));

            let fits = build(centre - 15, centre + 15);
            assert_eq!(fits.defects(straight.clone()), [] as [Json; 0], "{name}");
            let report = fits.route();
            let segments = &routed(&report).nets[0].segments;
            assert_eq!(segments.len(), 1, "{name}: {segments:?}");

            for (low, high) in [(centre - 14, centre + 15), (centre - 15, centre + 14)] {
                let tight = build(low, high);
                assert_eq!(
                    tight.defects(straight.clone()),
                    [obstructed("n", "m1")],
                    "{name}"
                );
                let report = tight.route();
                assert_eq!(
                    unrouted(&report),
                    ("n", ["guard".to_owned()].as_slice(), 1),
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn a_route_inside_the_cavity_stays_there() {
    let case = case(
        &[],
        &[("a", 140, 100), ("b", 260, 100)],
        &[],
        &[("n", ["a", "b"])],
    );
    for case in grids(case) {
        let report = case.route();
        let route = &routed(&report).nets[0];
        assert_eq!(route.segments.len(), 1);
        assert_eq!((route.segments[0].x0, route.segments[0].x1), (140, 260));
    }
}

#[test]
fn a_wire_and_a_landing_pad_keep_the_spacing_from_a_wall() {
    let mut case = case(
        &[],
        &[("a", 200, 100), ("b", 200, 60)],
        &[],
        &[("n", ["a", "b"])],
    );
    let clean = [] as [Json; 0];
    let hit = [obstructed("n", "m1")];
    // The inner faces are at x = 110 and 290 and y = 10 and 190.
    for (inside, outside) in [(125, 124), (275, 276)] {
        assert_eq!(case.defects(wire("n", (inside, 40), (inside, 160))), clean);
        assert_eq!(case.defects(wire("n", (outside, 40), (outside, 160))), hit);
    }
    for (inside, outside) in [(25, 24), (175, 176)] {
        assert_eq!(case.defects(wire("n", (140, inside), (260, inside))), clean);
        assert_eq!(case.defects(wire("n", (140, outside), (260, outside))), hit);
    }
    // A wire on the outside keeps it too: the outer face is at x = 100.
    assert_eq!(case.defects(wire("n", (85, 40), (85, 160))), clean);
    assert_eq!(case.defects(wire("n", (86, 40), (86, 160))), hit);

    for layer in case.problem["routing"]["layers"].as_array_mut().unwrap() {
        layer["via_pad"] = json!(20);
    }
    let via = |x: i64, y: i64| json!([{"name": "n", "vias": [{"x": x, "y": y}]}]);
    let both = [obstructed("n", "m1"), obstructed("n", "m2")];
    assert_eq!(case.defects(via(130, 100)), clean);
    assert_eq!(case.defects(via(129, 100)), both);
    assert_eq!(case.defects(via(200, 170)), clean);
    assert_eq!(case.defects(via(200, 171)), both);
}

#[test]
fn a_wire_and_a_landing_pad_keep_the_spacing_from_the_edges_of_an_opening() {
    let mut case = case(
        &[opening("left", 80, 120), opening("top", 80, 120)],
        &[("a", 200, 100), ("b", 200, 60)],
        &[],
        &[("n", ["a", "b"])],
    );
    let clean = [] as [Json; 0];
    let hit = [obstructed("n", "m1")];
    // Through the left wall: y from 80 + 15 to 120 - 15.
    for (inside, outside) in [(95, 94), (105, 106)] {
        assert_eq!(case.defects(wire("n", (60, inside), (160, inside))), clean);
        assert_eq!(case.defects(wire("n", (60, outside), (160, outside))), hit);
    }
    // Through the top wall: x from 180 + 15 to 220 - 15.
    for (inside, outside) in [(195, 194), (205, 206)] {
        assert_eq!(case.defects(wire("n", (inside, 150), (inside, 250))), clean);
        assert_eq!(case.defects(wire("n", (outside, 150), (outside, 250))), hit);
    }
    for layer in case.problem["routing"]["layers"].as_array_mut().unwrap() {
        layer["via_pad"] = json!(20);
    }
    let via = |x: i64, y: i64| json!([{"name": "n", "vias": [{"x": x, "y": y}]}]);
    let both = [obstructed("n", "m1"), obstructed("n", "m2")];
    assert_eq!(case.defects(via(105, 100)), clean);
    assert_eq!(case.defects(via(105, 101)), both);
    assert_eq!(case.defects(via(105, 99)), both);
    assert_eq!(case.defects(via(200, 195)), clean);
    assert_eq!(case.defects(via(201, 195)), both);
}

#[test]
fn openings_that_meet_leave_no_sliver_of_wall() {
    let case = case(
        &[opening("left", 85, 100), opening("left", 100, 115)],
        &[("in", 200, 100)],
        &[("out", 40, 100)],
        &[("n", ["out", "in"])],
    );
    assert_eq!(routed(&case.route()).nets[0].segments.len(), 1);
    assert_eq!(
        case.defects(wire("n", (40, 100), (200, 100))),
        [] as [Json; 0]
    );
}

#[test]
fn a_wall_is_solid_only_on_the_layers_it_declares() {
    let mut case = case(
        &[],
        &[("in", 200, 100)],
        &[("out", 40, 100)],
        &[("n", ["out", "in"])],
    );
    case.problem["blocks"][0]["obstructs"] = json!(["m1"]);
    assert_eq!(
        case.defects(wire("n", (40, 100), (200, 100))),
        [obstructed("n", "m1")]
    );
    let over = json!([{"name": "n", "segments": [
        {"layer": "m2", "x0": 40, "y0": 100, "x1": 200, "y1": 100}
    ]}]);
    assert_eq!(case.defects(over), [] as [Json; 0]);
    let report = case.route();
    assert_eq!(routed(&report).nets[0].vias.len(), 2);
}

#[test]
fn an_opening_between_tracks_fails_without_claiming_more_than_the_grid() {
    // 30 wide, which a wire at y = 105 passes, but no track runs there.
    let mut case = case(
        &[opening("left", 90, 120)],
        &[("in", 200, 100)],
        &[("out", 40, 100)],
        &[("n", ["out", "in"])],
    );
    assert_eq!(
        case.defects(wire("n", (40, 105), (200, 105))),
        [] as [Json; 0]
    );
    let report = case.route();
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(
        value["outcome"]["cause"],
        json!({"kind": "no_route", "net": "n", "after": [], "rings": ["guard"], "ring_count": 1})
    );
    // Pin tracks add the pins' coordinates, not the openings'.
    case.placement["blocks"][1]["y"] = json!(105);
    case.placement["blocks"][2]["y"] = json!(105);
    case.problem["routing"]["grid"]["pin_tracks"] = json!(true);
    assert_eq!(routed(&case.route()).nets[0].segments.len(), 1);
}

/// A pair about x = 200 between pins outside the ring and pins inside it.
fn paired(openings: &[Json]) -> Case {
    let mut case = case(
        openings,
        &[("il", 160, 100), ("ir", 240, 100)],
        &[("ol", 40, 100), ("or", 360, 100)],
        &[("a", ["ol", "il"]), ("b", ["or", "ir"])],
    );
    case.problem["symmetry_axes"] = json!([
        {"id": "x", "axis": "vertical", "pairs": [{"a": "il", "b": "ir"}]}
    ]);
    case.problem["routing"]["pairs"] = json!([{"a": "a", "b": "b", "axis": "x"}]);
    case.placement["axes"] = json!([{"id": "x", "twice_position": 400}]);
    case
}

fn mirrored(report: &RouteReport) -> bool {
    match &report.outcome {
        RouteOutcome::Routed { pairs, .. } => pairs[0].mirrored,
        other => panic!("{other:?}"),
    }
}

/// Plain, with pin tracks and with landing pads wider than the wire.
fn grids(case: Case) -> [Case; 3] {
    let mut pins = case.clone();
    pins.problem["routing"]["grid"]["pin_tracks"] = json!(true);
    let mut pads = case.clone();
    for layer in pads.problem["routing"]["layers"].as_array_mut().unwrap() {
        layer["via_pad"] = json!(20);
    }
    [case, pins, pads]
}

#[test]
fn a_pair_mirrors_through_openings_that_mirror() {
    let both = [opening("left", 85, 115), opening("right", 85, 115)];
    for case in grids(paired(&both)) {
        let report = case.route();
        assert!(mirrored(&report));
        assert_eq!(routed(&report).nets.len(), 2);
    }
}

#[test]
fn a_pair_mirrors_through_the_horizontal_walls_of_a_turned_ring() {
    // Turned half round, these openings in the local bottom wall are on top,
    // at x = 140 and 260, each the other's image about x = 200.
    let mut case = paired(&[opening("bottom", 145, 175), opening("bottom", 25, 55)]);
    case.placement["blocks"][0] =
        json!({"id": "guard", "x": 300, "y": 200, "orientation": "rotate_180"});
    case.placement["blocks"][3] = json!({"id": "ol", "x": 140, "y": 260});
    case.placement["blocks"][4] = json!({"id": "or", "x": 260, "y": 260});
    for case in grids(case) {
        let report = case.route();
        assert!(mirrored(&report));
        assert_eq!(routed(&report).nets.len(), 2);
    }
}

#[test]
fn an_opening_without_a_mirror_image_is_not_used_by_a_mirrored_pair() {
    // The right wall opens at y = 140 and the left at y = 100.
    let skew = [opening("left", 85, 115), opening("right", 125, 155)];
    for case in grids(paired(&skew)) {
        let report = case.route();
        assert!(!mirrored(&report));
        assert_eq!(routed(&report).nets.len(), 2);
    }
    // With a second opening on the right facing the left one, the pair
    // mirrors through those two, past the odd one.
    let mut openings = skew.to_vec();
    openings.push(opening("right", 45, 75));
    openings.push(opening("left", 45, 75));
    let report = paired(&openings).route();
    assert!(mirrored(&report));
}

#[test]
fn an_opening_carries_one_unpaired_net_per_layer() {
    // An opening of one track passes a wire on each layer, and no third.
    let mut three = case(
        &[opening("left", 85, 115)],
        &[("i", 160, 100), ("j", 160, 60), ("k", 160, 140)],
        &[("o", 40, 100), ("p", 40, 60), ("q", 40, 140)],
        &[("l", ["o", "i"]), ("m", ["p", "j"]), ("n", ["q", "k"])],
    );
    let report = three.route();
    assert_eq!(unrouted(&report), ("n", ["guard".to_owned()].as_slice(), 1));
    // A second opening lets the third through.
    three.problem["blocks"][0]["ring"]["openings"] =
        json!([opening("left", 85, 115), opening("left", 125, 155)]);
    assert_eq!(routed(&three.route()).nets.len(), 3);
}

#[test]
fn a_net_on_one_side_of_a_ring_names_none() {
    let mut case = case(
        &[],
        &[("in", 200, 100)],
        &[("o", 40, 100), ("p", 360, 100)],
        &[("n", ["o", "p"])],
    );
    case.problem["keep_outs"] =
        json!([{"id": "k", "rect": {"x0": 60, "y0": -100, "x1": 80, "y1": 300}}]);
    let report = case.route();
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(
        value["outcome"]["cause"],
        json!({"kind": "no_route", "net": "n", "after": []})
    );
}

#[test]
fn a_pin_on_an_inner_face_counts_as_in_the_cavity() {
    let guard = ["guard".to_owned()];
    // The inner faces are at x = 110 and 290 and y = 10 and 190; a dot
    // reaches 1 past its pin, so each block is shifted to touch its face.
    for (pin, (dx, dy), outer) in [
        ((110, 100), (1, 0), (40, 100)),
        ((290, 100), (-1, 0), (360, 100)),
        ((200, 10), (0, 1), (200, -60)),
        ((200, 190), (0, -1), (200, 260)),
    ] {
        let mut case = case(
            &[],
            &[("in", pin.0 + dx, pin.1 + dy)],
            &[("out", outer.0, outer.1)],
            &[("n", ["out", "in"])],
        );
        case.problem["blocks"][1]["pins"][0]["x"] = json!(-dx);
        case.problem["blocks"][1]["pins"][0]["y"] = json!(-dy);
        case.problem["routing"]["grid"]["pin_tracks"] = json!(true);
        let (problem, plan, placement) = case.inputs();
        assert!(check(&problem, &plan, &placement).unwrap().satisfied);
        assert_eq!(
            unrouted(&case.route()),
            ("n", guard.as_slice(), 1),
            "{pin:?}"
        );
    }
}

#[test]
fn pins_on_an_inner_face_and_inside_the_cavity_cross_no_ring() {
    let mut case = case(
        &[opening("left", 85, 115)],
        &[("a", 111, 100), ("b", 200, 100)],
        &[],
        &[("n", ["a", "b"])],
    );
    case.problem["blocks"][1]["pins"][0]["x"] = json!(-1);
    case.problem["routing"]["grid"]["pin_tracks"] = json!(true);
    case.problem["keep_outs"] =
        json!([{"id": "k", "rect": {"x0": 155, "y0": 20, "x1": 165, "y1": 180}}]);
    // The keep-out leaves no way round inside the cavity.
    let (problem, plan, placement) = case.inputs();
    assert!(check(&problem, &plan, &placement).unwrap().satisfied);
    let (net, rings, ring_count) = match case.route().outcome {
        RouteOutcome::Failed {
            cause:
                RouteCause::NoRoute {
                    net,
                    rings,
                    ring_count,
                    ..
                },
        } => (net, rings, ring_count),
        other => panic!("{other:?}"),
    };
    assert_eq!((net.as_str(), rings.len(), ring_count), ("n", 0, 0));
}

/// A wire of one net from the pin of `out`, outside the ring, to the pin of
/// `in`, inside it, crossing the wall through the given openings.
fn crossing(openings: &[Json]) -> Case {
    case(
        openings,
        &[("in", 200, 100)],
        &[("out", 40, 100)],
        &[("n", ["out", "in"])],
    )
}

#[test]
fn a_wire_through_an_opening_is_stretched_with_the_placement() {
    let case = crossing(&[opening("left", 85, 115)]);
    let (problem, plan, placement) = case.inputs();
    assert!(check(&problem, &plan, &placement).unwrap().satisfied);
    let routes = routed(&case.route()).clone();

    let report = compact_routes(&problem, &plan, &placement, &routes).unwrap();
    verify_compaction_routes(&problem, &plan, &placement, &routes, &report).unwrap();
    let RouteCompaction::Compacted { routes: after, .. } = report.routes.as_ref().unwrap() else {
        panic!("{:?}", report.routes);
    };
    assert!(check(&problem, &plan, &report.placement).unwrap().satisfied);
    assert!(
        check_routes(&problem, &plan, &report.placement, after)
            .unwrap()
            .satisfied
    );
    // The same wire, on the same layer, still centred in the same opening of
    // the placed wall, which the members and the crossing keep 30 wide.
    let (before, after) = (&routes.nets[0].segments, &after.nets[0].segments);
    assert_eq!(before.len(), after.len());
    assert!(after
        .iter()
        .zip(before)
        .all(|(a, b)| a.layer == b.layer && a.width == b.width && (a.y0, a.y1) == (b.y0, b.y1)));
    let place = |id: &str| {
        let b = report
            .placement
            .blocks
            .iter()
            .find(|b| b.id == id)
            .expect("placed");
        (b.x, b.y)
    };
    assert_eq!(place("guard").1, 0);
    // The wire runs on y = 100, the centre of the opening at y 85..115 of a
    // ring whose own low edge is 0: 10 of clearance on each side of a wire
    // of width 10.
    assert_eq!(after[0].y0, 100);
}

#[test]
fn a_narrower_opening_leaves_the_same_crossing_an_input_violation() {
    let wide = crossing(&[opening("left", 85, 115)]);
    let routes = routed(&wide.route()).clone();
    let mut narrow = wide.clone();
    narrow.problem["blocks"][0]["ring"]["openings"] = json!([opening("left", 85, 114)]);
    let (problem, plan, placement) = narrow.inputs();
    assert!(check(&problem, &plan, &placement).unwrap().satisfied);
    let defects: Vec<Json> = check_routes(&problem, &plan, &placement, &routes)
        .unwrap()
        .defects
        .iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    assert!(defects.contains(&obstructed("n", "m1")), "{defects:?}");
    let error = compact_routes(&problem, &plan, &placement, &routes).unwrap_err();
    let CompactError::RouteViolations(report) = &error else {
        panic!("{error:?}");
    };
    assert!(!report.satisfied);
}

#[test]
fn a_mirrored_ring_keeps_its_opening_under_compaction() {
    let mut case = crossing(&[opening("left", 85, 115)]);
    // The same outer rectangle turned about its own origin: the left opening
    // is then on the placed right wall, which `out` now faces.
    case.placement["blocks"][0] =
        json!({"id": "guard", "x": 300, "y": 0, "orientation": "mirror_x"});
    case.placement["blocks"][1] = json!({"id": "in", "x": 200, "y": 100});
    case.placement["blocks"][2] = json!({"id": "out", "x": 360, "y": 100});
    let (problem, plan, placement) = case.inputs();
    assert!(check(&problem, &plan, &placement).unwrap().satisfied);
    let routes = routed(&case.route()).clone();
    let report = compact_routes(&problem, &plan, &placement, &routes).unwrap();
    verify_compaction_routes(&problem, &plan, &placement, &routes, &report).unwrap();
    let RouteCompaction::Compacted { routes: after, .. } = report.routes.as_ref().unwrap() else {
        panic!("{:?}", report.routes);
    };
    assert!(
        check_routes(&problem, &plan, &report.placement, after)
            .unwrap()
            .satisfied
    );
    assert_eq!(after.nets[0].segments[0].y0, 100);
}

#[test]
fn emit_still_refuses_a_ringed_plan_with_routes() {
    let case = crossing(&[opening("left", 85, 115)]);
    let (problem, plan, placement) = case.inputs();
    let routes = routed(&case.route()).clone();
    let setup = json!({
        "schema": "analog-pcell.compose_setup/1", "pdk": {"variant": "sky130A"},
        "blocks": [], "options": {"cell_name": "top", "output": "top.gds"}
    });
    let setup = ComposeSetup::from_json(&setup.to_string()).unwrap();
    let error = emit(
        &problem,
        &plan,
        &placement,
        &setup,
        Path::new("."),
        Some(&routes),
    )
    .unwrap_err();
    assert!(
        matches!(&error, EmitError::Enclosure { rings } if rings == &["guard"]),
        "{error:?}"
    );
}

/// Compacts hand-drawn routes, requiring both checkers and the certificate
/// verifier to accept the result, and returns the returned routes.
fn stretched(case: &Case, nets: Json) -> (Placement, Routes) {
    let (problem, plan, placement) = case.inputs();
    assert!(check(&problem, &plan, &placement).unwrap().satisfied);
    let routes = routes_of(nets);
    let judged = check_routes(&problem, &plan, &placement, &routes).unwrap();
    assert!(judged.satisfied, "{:?}", judged.defects);
    let report = compact_routes(&problem, &plan, &placement, &routes).unwrap();
    verify_compaction_routes(&problem, &plan, &placement, &routes, &report).unwrap();
    let RouteCompaction::Compacted { routes: after, .. } = report.routes.as_ref().unwrap() else {
        panic!("{:?}", report.routes);
    };
    assert!(check(&problem, &plan, &report.placement).unwrap().satisfied);
    let judged = check_routes(&problem, &plan, &report.placement, after).unwrap();
    assert!(judged.satisfied, "{:?}", judged.defects);
    (report.placement.clone(), after.clone())
}

#[test]
fn a_wire_inside_the_cavity_keeps_its_room_under_compaction() {
    let case = case(
        &[],
        &[("a", 150, 100), ("b", 250, 100)],
        &[],
        &[("n", ["a", "b"])],
    );
    let wire = json!([{"name": "n", "segments": [
        {"layer": "m1", "x0": 150, "y0": 100, "x1": 250, "y1": 100}
    ]}]);
    let (placement, routes) = stretched(&case, wire);
    let at = |id: &str| {
        let b = placement
            .blocks
            .iter()
            .find(|b| b.id == id)
            .expect("placed");
        (b.x, b.y)
    };
    // The cavity holds the wire: its ends stay on the pins of `a` and `b`,
    // which the ring holds 10 inside its own walls.
    let s = &routes.nets[0].segments[0];
    assert_eq!((s.x0, s.y0), at("a"));
    assert_eq!((s.x1, s.y1), at("b"));
    assert!(s.x0 >= at("guard").0 + 20, "{s:?} {:?}", at("guard"));
}

#[test]
fn a_ring_obstructs_only_the_layers_it_names() {
    let mut case = crossing(&[]);
    case.problem["blocks"][0]["obstructs"] = json!(["m1"]);
    for i in 1..3 {
        case.problem["blocks"][i]["pins"][0]["layer"] = json!("m2");
    }
    // A solid wall, crossed on the layer the ring leaves alone.
    let wire = json!([{"name": "n", "segments": [
        {"layer": "m2", "x0": 40, "y0": 100, "x1": 200, "y1": 100}
    ]}]);
    let (placement, routes) = stretched(&case, wire);
    let s = &routes.nets[0].segments[0];
    let guard = placement.blocks.iter().find(|b| b.id == "guard").unwrap();
    assert!(s.x0 < guard.x && guard.x < s.x1, "{s:?} {guard:?}");
}

#[test]
fn a_via_on_the_rings_own_pin_keeps_its_place_with_a_landing_pad() {
    let mut case = crossing(&[]);
    case.problem["blocks"][0]["obstructs"] = json!(["m1"]);
    case.problem["blocks"][0]["pins"] = json!([{"name": "p", "x": 5, "y": 100, "layer": "m1"}]);
    case.problem["nets"] = json!([{"name": "v", "pins": [
        {"block": "guard", "pin": "p"}, {"block": "in", "pin": "p"}
    ]}]);
    // A pad wider than the via square on the layer the ring leaves alone.
    case.problem["routing"]["layers"][1]["via_pad"] = json!(20);
    let nets = json!([{"name": "v",
        "segments": [{"layer": "m2", "x0": 105, "y0": 100, "x1": 200, "y1": 100}],
        "vias": [{"x": 105, "y": 100, "count": 1}, {"x": 200, "y": 100, "count": 1}]}]);
    let (placement, routes) = stretched(&case, nets);
    let at = |id: &str| {
        let b = placement
            .blocks
            .iter()
            .find(|b| b.id == id)
            .expect("placed");
        (b.x, b.y)
    };
    // The via only the exemption lets sit in the wall stays on the pin.
    let via = &routes.nets[0].vias[0];
    assert_eq!((via.x - at("guard").0, via.y - at("guard").1), (5, 100));
    assert_eq!(
        (routes.nets[0].vias[1].x, routes.nets[0].vias[1].y),
        at("in")
    );
}

#[test]
fn a_wall_holds_a_wire_outside_the_ring_and_its_bound_cannot_be_forged() {
    let case = case(
        &[opening("left", 85, 115)],
        &[("in", 200, 100)],
        &[("u", 120, 215), ("v", 280, 215)],
        &[("n", ["u", "v"])],
    );
    let (problem, plan, placement) = case.inputs();
    assert!(check(&problem, &plan, &placement).unwrap().satisfied);
    let routes = routes_of(json!([{"name": "n", "segments": [
        {"layer": "m1", "x0": 120, "y0": 215, "x1": 280, "y1": 215}
    ]}]));
    assert!(
        check_routes(&problem, &plan, &placement, &routes)
            .unwrap()
            .satisfied
    );
    let report = compact_routes(&problem, &plan, &placement, &routes).unwrap();
    verify_compaction_routes(&problem, &plan, &placement, &routes, &report).unwrap();
    // Height: the ring, the spacing its top wall asks of the wire, and the
    // wire's own half widths, 200 + 10 + 10.
    assert_eq!(report.height.extent, 220);

    // The clearance a wall asks of the wire is in the proof, and the
    // verifier rebuilds its bound from the documents.
    let wall_clearance = |report: &CompactReport| {
        let term = report
            .height
            .cases
            .iter()
            .flat_map(|c| &c.terms)
            .find(|t| {
                t.kind == TermKind::RouteClearance && t.shapes.iter().any(|s| s.contains(".walls["))
            })
            .expect("a clearance against a wall");
        (term.gap, term.minimum)
    };
    assert_eq!(wall_clearance(&report), (Some(10), 214));

    let mut forged = report.clone();
    for term in forged.height.cases.iter_mut().flat_map(|c| &mut c.terms) {
        if term.kind == TermKind::RouteClearance
            && term.shapes.iter().any(|s| s.contains(".walls["))
        {
            term.minimum += 1;
        }
    }
    let error =
        verify_compaction_routes(&problem, &plan, &placement, &routes, &forged).unwrap_err();
    assert!(error.contains("should have minimum 214"), "{error}");
}

/// A ring obstructing `m1` alone, with an `m1` pin in its right wall that no
/// net uses, a dot in the cavity and one outside at x = 307. The `m2` pad is
/// 26 wide, so a via held to that pin reaches 8 past the ring.
fn pinned_wall(openings: &[Json], inner: &str) -> Case {
    let mut case = case(
        openings,
        &[("in", 250, 100)],
        &[("out", 307, 100)],
        &[("n", ["in", "out"])],
    );
    case.problem["blocks"][0]["obstructs"] = json!(["m1"]);
    case.problem["blocks"][0]["pins"] = json!([{"name": "u", "x": 195, "y": 100, "layer": "m1"}]);
    case.problem["blocks"][1]["pins"][0]["layer"] = json!(inner);
    case.problem["blocks"][2]["pins"][0]["layer"] = json!("m2");
    case.problem["routing"]["layers"][1]["via_pad"] = json!(26);
    case
}

/// Compacts `nets`, requires every check to pass, and returns the report.
fn accepted(case: &Case, nets: &Json) -> CompactReport {
    let (problem, plan, placement) = case.inputs();
    stretched(case, nets.clone());
    compact_routes(&problem, &plan, &placement, &routes_of(nets.clone())).unwrap()
}

/// What the verifier says of `report` with its width proof extended by the
/// equality that holds via 0 to x = 195 of `block`, read both ways. The two
/// cancel, so the sum still proves the extent and only the equality is judged.
fn with_exemption(
    case: &Case,
    nets: &Json,
    report: &CompactReport,
    block: &str,
) -> Result<(), String> {
    let mut report = report.clone();
    let proof = &mut report.width.cases[0];
    for (sense, minimum) in [(Sense::AtLeast, -195), (Sense::AtMost, 195)] {
        proof.terms.push(Term {
            kind: TermKind::RouteExempt,
            constraint: None,
            blocks: Vec::new(),
            shapes: vec!["nets[0].vias[0]".to_owned(), block.to_owned()],
            sense: Some(sense),
            side: None,
            gap: None,
            minimum,
            coefficient: Fraction {
                numerator: 1,
                denominator: 1,
            },
        });
    }
    proof.term_count = proof.terms.len() as u64;
    let (problem, plan, placement) = case.inputs();
    let routes = routes_of(nets.clone());
    verify_compaction_routes(&problem, &plan, &placement, &routes, &report)
}

#[test]
fn a_via_clear_in_an_opening_is_not_held_to_an_unrelated_pin() {
    let case = pinned_wall(&[opening("right", 85, 115)], "m1");
    let nets = json!([{"name": "n",
        "segments": [
            {"layer": "m1", "x0": 250, "y0": 100, "x1": 295, "y1": 100},
            {"layer": "m2", "x0": 295, "y0": 100, "x1": 307, "y1": 100}
        ],
        "vias": [{"x": 295, "y": 100, "count": 1}]}]);
    let report = accepted(&case, &nets);
    // The ring, the least gap to a block outside it, and that block.
    assert_eq!(report.width.extent, 200 + 1 + 2);
    let error = with_exemption(&case, &nets, &report, "blocks[0]").unwrap_err();
    assert!(
        error.contains("RouteExempt") && error.contains("does not follow"),
        "{error}"
    );

    // The pin changes nothing: without it the report is the same.
    let mut without = case.clone();
    without.problem["blocks"][0]["pins"] = json!([]);
    assert_eq!(accepted(&without, &nets), report);
}

#[test]
fn only_a_via_too_near_a_solid_wall_is_held_to_the_pin() {
    let nets = json!([{"name": "n",
        "segments": [{"layer": "m2", "x0": 250, "y0": 100, "x1": 307, "y1": 100}],
        "vias": [{"x": 295, "y": 100, "count": 1}]}]);
    // The m1 pad is 10 wide and keeps 10 on both sides: 30 is just enough.
    for (openings, held) in [
        (vec![], true),
        (vec![opening("right", 85, 114)], true),
        (vec![opening("right", 86, 115)], true),
        (vec![opening("right", 85, 115)], false),
    ] {
        let case = pinned_wall(&openings, "m2");
        let report = accepted(&case, &nets);
        // Held to the pin at 195, the via's m2 pad ends at 195 + 13.
        let extent = if held { 208 } else { 203 };
        assert_eq!(report.width.extent, extent, "{openings:?}");
        let exemptions: Vec<_> = report
            .width
            .cases
            .iter()
            .flat_map(|c| &c.terms)
            .filter(|t| t.kind == TermKind::RouteExempt)
            .collect();
        assert_eq!(!exemptions.is_empty(), held, "{openings:?}");
        // The term names the ring itself, whichever wall the pin is in.
        for term in exemptions {
            assert_eq!(term.shapes, ["nets[0].vias[0]", "blocks[0]"]);
        }
        let judged = |block: &str| with_exemption(&case, &nets, &report, block);
        assert_eq!(judged("blocks[0]").is_ok(), held, "{openings:?}");
        assert!(judged("blocks[0].walls[0]").is_err());
        assert!(judged("blocks[0].walls[1]").is_err());
    }
}
