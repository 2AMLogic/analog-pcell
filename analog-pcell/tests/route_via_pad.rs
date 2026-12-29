//! `routing.layers[].via_pad`: landing pads wider than the wire.
//!
//! The router's output is judged here by rectangles built from the documents,
//! sharing no code with the router, the route checker or compaction.

use analog_pcell::{
    check_routes, compact_routes, route, verify_compaction_routes, LayoutPlan, Placement, Problem,
    Route, RouteCheckReport, RouteCompaction, RouteOutcome, Routes,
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
    (
        Problem::from_json(&case.problem.to_string()).unwrap(),
        LayoutPlan::from_json(&json!({"device_groups": ids}).to_string()).unwrap(),
        Placement::from_json(&case.placement.to_string()).unwrap(),
    )
}

fn judge(case: &Case, routes: &Json) -> RouteCheckReport {
    let (problem, plan, placement) = inputs(case);
    let routes = Routes::from_json(&routes.to_string()).unwrap();
    check_routes(&problem, &plan, &placement, &routes).unwrap()
}

fn defects(report: &RouteCheckReport) -> Vec<Json> {
    report
        .defects
        .iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect()
}

fn block(id: &str, pins: &[(&str, i64, i64, &str)]) -> Json {
    let pins: Vec<Json> = pins
        .iter()
        .map(|&(name, x, y, layer)| json!({"name": name, "x": x, "y": y, "layer": layer}))
        .collect();
    json!({"id": id, "bbox": {"x0": -1, "y0": -1, "x1": 1, "y1": 1}, "obstructs": [], "pins": pins})
}

fn at(id: &str, x: i64, y: i64) -> Json {
    json!({"id": id, "x": x, "y": y, "orientation": "none"})
}

/// Width, spacing and via of 10.
fn routing(pads: [Option<i64>; 2], pin_tracks: bool, pitch: i64) -> Json {
    let mut layers = [
        json!({"id": "m1", "width": 10, "spacing": 10, "sheet_resistance": 100}),
        json!({"id": "m2", "width": 10, "spacing": 10, "sheet_resistance": 100}),
    ];
    for (layer, pad) in layers.iter_mut().zip(pads) {
        if let Some(pad) = pad {
            layer["via_pad"] = json!(pad);
        }
    }
    json!({
        "layers": layers,
        "via": {"size": 10, "resistance": 1000},
        "grid": {"pitch": pitch, "x": 0, "y": 0, "pin_tracks": pin_tracks}
    })
}

/// A net's name and its pins as `(x, y, layer)`.
type Net<'a> = (&'a str, &'a [(i64, i64, &'a str)]);

/// One pin per block, each block named after its net and index.
fn simple(nets: &[Net<'_>], routing: Json) -> Case {
    let (mut blocks, mut places, mut lists) = (Vec::new(), Vec::new(), Vec::new());
    for (name, pins) in nets {
        let mut list = Vec::new();
        for (k, &(x, y, layer)) in pins.iter().enumerate() {
            let id = format!("{name}{k}");
            blocks.push(block(&id, &[("p", 0, 0, layer)]));
            places.push(at(&id, x, y));
            list.push(json!({"block": id, "pin": "p"}));
        }
        lists.push(json!({"name": name, "pins": list}));
    }
    Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": blocks, "nets": lists, "routing": routing,
            "outline": {"x0": -100, "y0": -100, "x1": 400, "y1": 300}
        }),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": places, "axes": []
        }),
    }
}

/// `u` climbs to the other layer at x = 100 and back at its far pin; `v` runs
/// on layer `l`, `apart` above `u`, past both layer changes. Only layer `l`
/// has a pad, of side 30.
fn past_a_change(l: usize, apart: i64, padded: bool) -> (Case, Json) {
    let id = ["m1", "m2"];
    let mut pads = [None, None];
    if padded {
        pads[l] = Some(30);
    }
    let case = simple(
        &[
            ("u", &[(0, 0, "m1"), (200, 0, "m1")]),
            ("v", &[(0, apart, id[l]), (200, apart, id[l])]),
        ],
        routing(pads, false, 20),
    );
    let routes = json!({"schema": "analog-pcell.routes/1", "dbu_nm": 1, "nets": [
        {"name": "u", "segments": [
            {"layer": "m1", "x0": 0, "y0": 0, "x1": 100, "y1": 0},
            {"layer": "m2", "x0": 100, "y0": 0, "x1": 200, "y1": 0}
        ], "vias": [{"x": 100, "y": 0}, {"x": 200, "y": 0}]},
        {"name": "v", "segments": [
            {"layer": id[l], "x0": 0, "y0": apart, "x1": 200, "y1": apart}
        ]}
    ]});
    (case, routes)
}

#[test]
fn a_wire_clear_of_the_wire_but_not_the_pad_is_a_defect_on_each_layer() {
    for (l, layer) in ["m1", "m2"].into_iter().enumerate() {
        // The pad reaches 15 from the centre and the wire 5 from its own.
        for (apart, expected) in [
            (30, None),
            (
                29,
                Some(
                    json!({"kind": "spacing", "nets": ["u", "v"], "layer": layer,
                             "measured": 9, "required": 10}),
                ),
            ),
            (
                21,
                Some(
                    json!({"kind": "spacing", "nets": ["u", "v"], "layer": layer,
                             "measured": 1, "required": 10}),
                ),
            ),
            (
                20,
                Some(json!({"kind": "short", "nets": ["u", "v"], "layer": layer})),
            ),
        ] {
            let (case, routes) = past_a_change(l, apart, true);
            let report = judge(&case, &routes);
            assert_eq!(
                defects(&report),
                Vec::from_iter(expected),
                "{layer} {apart}"
            );
            let (case, routes) = past_a_change(l, apart, false);
            assert!(judge(&case, &routes).satisfied, "{layer} {apart}");
        }
    }
}

#[test]
fn a_pad_is_judged_against_the_outline() {
    for (pad, area) in [(30, None), (32, Some(32)), (40, Some(5 * 40))] {
        let mut case = simple(
            &[("u", &[(0, 0, "m1"), (100, 0, "m2")])],
            routing([Some(10), Some(pad)], false, 20),
        );
        case.problem["outline"] = json!({"x0": -100, "y0": -15, "x1": 400, "y1": 300});
        let routes = json!({"schema": "analog-pcell.routes/1", "dbu_nm": 1, "nets": [
            {"name": "u", "segments": [{"layer": "m1", "x0": 0, "y0": 0, "x1": 100, "y1": 0}],
             "vias": [{"x": 100, "y": 0}]}
        ]});
        let expected = area.map(|area| json!({"kind": "outline", "net": "u", "area": area}));
        assert_eq!(defects(&judge(&case, &routes)), Vec::from_iter(expected));
    }
}

#[test]
fn a_pad_smaller_than_the_via_is_an_input_error() {
    let case = simple(
        &[("u", &[(0, 0, "m1"), (100, 0, "m1")])],
        routing([None, Some(9)], false, 20),
    );
    let (problem, plan, placement) = inputs(&case);
    let error = route(&problem, &plan, &placement).unwrap_err();
    assert!(
        error.to_string().contains("routing.layers[1].via_pad"),
        "{error}"
    );
}

#[test]
fn a_change_whose_pad_would_notch_its_own_wire_is_moved() {
    // `u`'s straight m2 wire runs 22 above its third pin, which is on m1. A
    // change at that pin with a pad of 30 would leave a gap of 2 to the wire.
    for (pads, change) in [([None, None], 0), ([None, Some(30)], 22)] {
        let mut case = simple(
            &[("u", &[(0, 22, "m2"), (200, 22, "m2"), (100, 0, "m1")])],
            routing(pads, true, 200),
        );
        // m1 is dear, so the change is made as early as the rules allow.
        case.problem["routing"]["layers"][0]["sheet_resistance"] = json!(1000);
        case.problem["routing"]["route_unpaired"] = json!(true);
        let (problem, plan, placement) = inputs(&case);
        let report = route(&problem, &plan, &placement).unwrap();
        let RouteOutcome::Routed { routes, check, .. } = report.outcome else {
            panic!("{:?}", report.outcome);
        };
        assert!(check.satisfied);
        let vias: Vec<_> = routes.nets[0].vias.iter().map(|v| (v.x, v.y)).collect();
        assert_eq!(vias, [(100, change)], "{pads:?}");
    }
}

/// A rectangle in doubled coordinates, and whether it is drawn (not a pin).
type Rect = ([i64; 4], bool);

fn pins_of(case: &Case, name: &str) -> Vec<(String, i64, i64)> {
    let by = |list: &Json, key: &str, id: &Json| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|b| b[key] == *id)
            .unwrap()
            .clone()
    };
    let net = by(&case.problem["nets"], "name", &json!(name));
    net["pins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let block = by(&case.problem["blocks"], "id", &p["block"]);
            let at = by(&case.placement["blocks"], "id", &p["block"]);
            let pin = by(&block["pins"], "name", &p["pin"]);
            let int = |v: &Json| v.as_i64().unwrap();
            (
                pin["layer"].as_str().unwrap().to_owned(),
                int(&at["x"]) + int(&pin["x"]),
                int(&at["y"]) + int(&pin["y"]),
            )
        })
        .collect()
}

/// Everything a net puts on one layer.
fn rects(case: &Case, route: &Route, layer: usize) -> Vec<Rect> {
    let routing = &case.problem["routing"];
    let spec = &routing["layers"][layer];
    let id = spec["id"].as_str().unwrap();
    let width = spec["width"].as_i64().unwrap();
    let size = routing["via"]["size"].as_i64().unwrap();
    let pad = spec["via_pad"].as_i64().unwrap_or(size);
    let around =
        |x: i64, y: i64, dx: i64, dy: i64| [2 * x - dx, 2 * y - dy, 2 * x + dx, 2 * y + dy];
    let mut rects: Vec<Rect> = pins_of(case, &route.name)
        .into_iter()
        .filter(|p| p.0 == id)
        .map(|(_, x, y)| (around(x, y, width, width), false))
        .collect();
    for v in &route.vias {
        for k in 0..v.count as i64 {
            let offset = (2 * k + 1 - v.count as i64) * size;
            let [x0, y0, x1, y1] = around(v.x, v.y, pad, pad);
            rects.push(([x0 + offset, y0, x1 + offset, y1], true));
        }
    }
    for s in route.segments.iter().filter(|s| s.layer == id) {
        let w = s.width.unwrap_or(width);
        let r = if s.y0 == s.y1 {
            [2 * s.x0, 2 * s.y0 - w, 2 * s.x1, 2 * s.y0 + w]
        } else {
            [2 * s.x0 - w, 2 * s.y0, 2 * s.x0 + w, 2 * s.y1]
        };
        rects.push((r, true));
    }
    rects
}

/// Every pad-to-anything rule between nets and within each net.
fn breaches(case: &Case, routes: &Routes) -> Vec<String> {
    let mut breaches = Vec::new();
    for layer in 0..2 {
        let spec = &case.problem["routing"]["layers"][layer];
        let id = spec["id"].as_str().unwrap();
        let near = 2 * spec["spacing"].as_i64().unwrap();
        let drawn: Vec<Vec<Rect>> = routes
            .nets
            .iter()
            .map(|route| rects(case, route, layer))
            .collect();
        for (i, a) in drawn.iter().enumerate() {
            raster(a, near, id, &mut breaches);
            for b in &drawn[..i] {
                for &(p, p_drawn) in a {
                    for &(q, q_drawn) in b {
                        let over_x = p[2].min(q[2]) - p[0].max(q[0]);
                        let over_y = p[3].min(q[3]) - p[1].max(q[1]);
                        let meet = over_x >= 0 && over_y >= 0 && (over_x, over_y) != (0, 0);
                        let gap = (-over_x).max(-over_y);
                        if (p_drawn || q_drawn) && (meet || gap < near) {
                            breaches.push(format!("{id}: {p:?} against {q:?}"));
                        }
                    }
                }
            }
        }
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

const PITCH: i64 = 27;
const TWICE: i64 = 16 * PITCH;

/// Two mirrored pairs and an unpaired net, pads up to 40 on each layer, and
/// pins three lattice pitches apart, a few dbu off it on pin tracks.
fn random_case(seed: u64, pin_tracks: bool) -> Case {
    let mut r = Random(seed);
    let mut sites: Vec<(i64, i64)> = (0..3).flat_map(|i| (0..6).map(move |j| (i, j))).collect();
    let (mut blocks, mut places, mut nets) = (Vec::new(), Vec::new(), Vec::new());
    let jitter = |r: &mut Random| if pin_tracks { r.below(9) - 4 } else { 0 };
    let mut site = |r: &mut Random| {
        let (i, j) = sites.remove(r.below(sites.len() as i64) as usize);
        (3 * PITCH * i + jitter(r), 3 * PITCH * j + jitter(r))
    };
    let mut add = |id: String, x: i64, y: i64, list: &mut Vec<Json>| {
        blocks.push(block(&id, &[("p", 0, 0, "m1")]));
        places.push(at(&id, x, y));
        list.push(json!({"block": id, "pin": "p"}));
    };
    for names in [["a", "b"], ["c", "d"]] {
        let mut lists = [Vec::new(), Vec::new()];
        for k in 0..2 + r.below(2) {
            let (x, y) = site(&mut r);
            for (side, x) in [x, TWICE - x].into_iter().enumerate() {
                add(format!("{}{k}", names[side]), x, y, &mut lists[side]);
            }
        }
        for (name, list) in names.into_iter().zip(lists) {
            nets.push(json!({"name": name, "pins": list}));
        }
    }
    let mut list = Vec::new();
    for k in 0..2 {
        let (x, y) = site(&mut r);
        add(
            format!("e{k}"),
            if k == 0 { x } else { TWICE - x },
            y,
            &mut list,
        );
    }
    nets.push(json!({"name": "e", "pins": list}));
    // The axis needs a block it constrains.
    blocks.push(block("anchor", &[]));
    places.push(at("anchor", TWICE / 2, -80));
    let pad = |r: &mut Random| Some(10 + r.below(31));
    let mut routing = routing([pad(&mut r), pad(&mut r)], pin_tracks, PITCH);
    let spacing = [10, 0, 16][(seed % 3) as usize];
    for layer in routing["layers"].as_array_mut().unwrap() {
        layer["spacing"] = json!(spacing);
    }
    routing["pairs"] = json!([
        {"a": "a", "b": "b", "axis": "x"}, {"a": "c", "b": "d", "axis": "x"}
    ]);
    routing["route_unpaired"] = json!(true);
    Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": blocks, "nets": nets, "routing": routing,
            "symmetry_axes": [{"id": "x", "axis": "vertical", "self_symmetric": ["anchor"]}],
            "outline": {"x0": -30, "y0": -100, "x1": TWICE + 30, "y1": 450}
        }),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": places,
            "axes": [{"id": "x", "twice_position": TWICE}]
        }),
    }
}

fn mirrored(a: &Route, b: &Route) -> bool {
    let wires = |route: &Route, flip: bool| {
        let mut wires: Vec<_> = route
            .segments
            .iter()
            .map(|s| {
                let (x0, x1) = if flip {
                    (TWICE - s.x1, TWICE - s.x0)
                } else {
                    (s.x0, s.x1)
                };
                (s.layer.clone(), x0, s.y0, x1, s.y1, s.width)
            })
            .collect();
        wires.sort();
        wires
    };
    let vias = |route: &Route, flip: bool| {
        let mut vias: Vec<_> = route
            .vias
            .iter()
            .map(|v| (if flip { TWICE - v.x } else { v.x }, v.y, v.count))
            .collect();
        vias.sort_unstable();
        vias
    };
    wires(a, false) == wires(b, true) && vias(a, false) == vias(b, true)
}

#[test]
fn every_route_returned_with_pads_is_clean_on_both_grids() {
    for pin_tracks in [false, true] {
        let (mut clean, mut mirrors, mut changes, mut compacted) = (0, 0, 0, 0);
        for seed in 0..200 {
            let case = random_case(seed, pin_tracks);
            let (problem, plan, placement) = inputs(&case);
            let report = route(&problem, &plan, &placement).unwrap();
            let RouteOutcome::Routed {
                routes,
                check,
                pairs,
                ..
            } = report.outcome
            else {
                continue;
            };
            clean += 1;
            assert!(check.satisfied, "seed {seed}: {:?}", check.defects);
            assert_eq!(breaches(&case, &routes), [""; 0], "seed {seed}");
            changes += routes.nets.iter().map(|n| n.vias.len()).sum::<usize>();
            for pair in pairs.iter().filter(|p| p.mirrored) {
                let net = |name: &str| routes.nets.iter().find(|n| n.name == name).unwrap();
                assert!(mirrored(net(&pair.a), net(&pair.b)), "seed {seed}");
                mirrors += 1;
            }
            // Compaction and its verifier agree about the same pads.
            if seed % 5 == 0 {
                let report = compact_routes(&problem, &plan, &placement, &routes).unwrap();
                verify_compaction_routes(&problem, &plan, &placement, &routes, &report)
                    .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
                if let Some(RouteCompaction::Compacted { routes: moved, .. }) = &report.routes {
                    let judged = check_routes(&problem, &plan, &report.placement, moved).unwrap();
                    assert!(judged.satisfied, "seed {seed}: {:?}", judged.defects);
                    compacted += 1;
                }
            }
        }
        // The property must not hold for want of routes or layer changes.
        assert!(
            clean > 60 && mirrors > 30 && changes > 100 && compacted > 10,
            "pin tracks {pin_tracks}: {clean} {mirrors} {changes} {compacted}"
        );
    }
}

/// Compacting a wire that runs beside a layer change brings it to the pad,
/// not to the via.
#[test]
fn compaction_keeps_the_pad_clear() {
    for l in 0..2 {
        for padded in [false, true] {
            let (mut case, routes) = past_a_change(l, 60, padded);
            // `v`'s blocks are free to move down towards `u`.
            case.problem.as_object_mut().unwrap().remove("outline");
            let (problem, plan, placement) = inputs(&case);
            let routes = Routes::from_json(&routes.to_string()).unwrap();
            let report = compact_routes(&problem, &plan, &placement, &routes).unwrap();
            verify_compaction_routes(&problem, &plan, &placement, &routes, &report).unwrap();
            let Some(RouteCompaction::Compacted { routes: moved, .. }) = &report.routes else {
                panic!("{:?}", report.routes);
            };
            let y = |n: usize| moved.nets[n].segments[0].y0;
            let apart = (y(1) - y(0)).abs();
            let judged = check_routes(&problem, &plan, &report.placement, moved).unwrap();
            assert!(judged.satisfied, "{:?}", judged.defects);
            assert_eq!(apart, if padded { 30 } else { 20 }, "layer {l}");
        }
    }
}

/// `u` runs on m1 with a via just below its wire: the m1 pad overlaps the wire
/// by 6 and the far larger m2 pad holds the wire's whole width. Contact is the
/// m1 pad's to keep, and the m2 pad's box says nothing about it.
#[test]
fn compaction_keeps_a_contact_of_the_smaller_pad_inside_the_larger() {
    let mut case = simple(
        &[("u", &[(10, 145, "m1"), (150, 145, "m1")])],
        routing([None, Some(40)], false, 20),
    );
    case.problem["blocks"].as_array_mut().unwrap().push(json!({
        "id": "block", "bbox": {"x0": -100, "y0": -100, "x1": 100, "y1": 100},
        "obstructs": [], "pins": []
    }));
    case.placement["blocks"]
        .as_array_mut()
        .unwrap()
        .push(at("block", 0, 0));
    let (problem, plan, placement) = inputs(&case);
    let input = json!({
        "schema": "analog-pcell.routes/1", "dbu_nm": 1,
        "nets": [{
            "name": "u",
            "segments": [{"layer": "m1", "x0": 10, "y0": 145, "x1": 150, "y1": 145}],
            "vias": [{"x": 140, "y": 141}]
        }]
    });
    assert!(judge(&case, &input).satisfied);
    let routes = Routes::from_json(&input.to_string()).unwrap();

    let report = compact_routes(&problem, &plan, &placement, &routes).unwrap();
    let Some(RouteCompaction::Compacted { routes: moved, .. }) = &report.routes else {
        panic!("not compacted: {:?}", report.routes);
    };
    let verify = |report| verify_compaction_routes(&problem, &plan, &placement, &routes, report);
    assert_eq!(verify(&report), Ok(()));
    let (wire, via) = (&moved.nets[0].segments[0], &moved.nets[0].vias[0]);
    // Half the wire and half the m1 pad.
    assert!((wire.y0 - via.y).abs() <= 10, "apart: {wire:?} {via:?}");

    // The verifier refuses the same via moved off the wire.
    let y = wire.y0 - 20;
    let mut broken = report.clone();
    let Some(RouteCompaction::Compacted { routes: moved, .. }) = &mut broken.routes else {
        unreachable!()
    };
    moved.nets[0].vias[0].y = y;
    let refused = verify(&broken).unwrap_err();
    assert!(refused.contains("contact"), "{refused}");
}

/// Without `via_pad` a row of vias is judged square by square: a pin across
/// its western square and short of its eastern one is both defects.
#[test]
fn a_via_row_without_pads_keeps_every_defect() {
    let case = simple(
        &[
            ("u", &[(100, 100, "m1"), (200, 100, "m2")]),
            ("v", &[(-9, 0, "m1"), (-9, 200, "m1")]),
        ],
        routing([None, None], false, 20),
    );
    let routes = json!({
        "schema": "analog-pcell.routes/1", "dbu_nm": 1,
        "nets": [{"name": "u", "segments": [], "vias": [{"x": 0, "y": 0, "count": 2}]}]
    });
    assert_eq!(
        defects(&judge(&case, &routes)),
        [
            json!({"kind": "short", "nets": ["u", "v"], "layer": "m1"}),
            json!({"kind": "spacing", "nets": ["u", "v"], "layer": "m1",
                   "measured": 4, "required": 10}),
            json!({"kind": "open", "net": "u", "pieces": 2}),
        ]
    );
}

/// The five-transistor OTA on `sg13g2` as `place --seed 7` leaves it. Every
/// block obstructs `Metal1`, so each pin is left through a via. The `VDD` pins
/// and the `N1` pins of a PMOS block are 0.67 um apart, and whichever of the
/// two nets goes first runs where the other needs its pad.
fn sg13g2_ota(reserve: bool) -> analog_pcell::RouteReport {
    let mut problem: Json = serde_json::from_str(include_str!(
        "../../fixtures/routed-ota-sg13g2/problem.json"
    ))
    .unwrap();
    assert_eq!(problem["routing"]["reserve_pin_pads"], json!(true));
    if !reserve {
        problem["routing"]
            .as_object_mut()
            .unwrap()
            .remove("reserve_pin_pads");
    }
    let block = |id: &str, x: i64, y: i64, orientation: &str| json!({"id": id, "x": x, "y": y, "orientation": orientation});
    let placement = json!({"schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": [
        block("m1", 690, -1500, "none"),
        block("m2", 690, 4540, "mirror_y"),
        block("m3", -1190, 5950, "none"),
        block("m4", 3510, 5950, "mirror_x"),
        block("m5", -1500, 560, "none"),
    ], "axes": [{"id": "diff", "twice_position": 3040}, {"id": "load", "twice_position": 2320}]});
    let plan = include_str!("../../fixtures/routed-ota-sg13g2/plan.json");
    route(
        &Problem::from_json(&problem.to_string()).unwrap(),
        &LayoutPlan::from_json(plan).unwrap(),
        &Placement::from_json(&placement.to_string()).unwrap(),
    )
    .unwrap()
}

#[test]
fn reserving_pin_pads_routes_an_ota_that_no_net_order_routes() {
    let without = serde_json::to_value(sg13g2_ota(false)).unwrap();
    assert_eq!(without["order_search"]["end"], "all_orders_failed");
    assert_eq!(without["outcome"]["cause"]["kind"], "no_route");

    let with = sg13g2_ota(true);
    assert_eq!(with.order_search.as_ref().unwrap().attempts, 1);
    match &with.outcome {
        RouteOutcome::Routed { nets, check, .. } => {
            assert_eq!(nets.len(), 4);
            assert!(check.satisfied, "{check:?}");
        }
        other => panic!("{other:?}"),
    }
}
