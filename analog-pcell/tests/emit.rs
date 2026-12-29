//! The emitter: the five-transistor case from `place`, and every refusal.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use analog_pcell::{
    emit, place, route, ComposeRequest, ComposeRouting, ComposeSetup, Defect, Document, EmitError,
    InputError, Kind, LayoutPlan, Leg, Mismatch, Options, Orientation, Outcome, PlaceReport,
    Placement, Point, Problem, RouteOutcome, RouteProblem, Routes, Waypoint,
};
use serde_json::{json, Value as Json};

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn json_of(path: &Path) -> Json {
    serde_json::from_str(&read(path)).unwrap()
}

/// A scratch directory per test, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "analog-pcell-emit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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

/// A `klt gen` response for a rigid block of a problem, drawn from the
/// block's own footprint: the two agree unless a test changes one of them.
fn report(block: &Json) -> Json {
    let bbox = &block["bbox"];
    let um = |key: &str| bbox[key].as_i64().unwrap() as f64 / 1000.0;
    json!({
        "schema_version": 1,
        "generator": "mos_array",
        "cell_name": block["id"],
        "gds_path": format!("{}.gds", block["id"].as_str().unwrap()),
        "pdk": {"name": "sky130A", "variant": "sky130A", "version": "open_pdks f6eeac7d"},
        "dbu_um": 0.001,
        "bbox_um": {"x0": um("x0"), "y0": um("y0"), "x1": um("x1"), "y1": um("y1")},
        "ports": block
            .get("pins")
            .and_then(Json::as_array)
            .unwrap_or(&Vec::new())
            .iter()
            .map(|pin| json!({
                "name": pin["name"],
                "x_um": pin["x"].as_i64().unwrap() as f64 / 1000.0,
                "y_um": pin["y"].as_i64().unwrap() as f64 / 1000.0,
                "layer": {"layer": 67, "datatype": 20}
            }))
            .collect::<Vec<_>>(),
        "warnings": []
    })
}

/// Writes one response per rigid block of the problem under `gen/`, as the
/// committed setup names them, and returns them by block id.
fn write_reports(scratch: &Scratch, problem: &Json) {
    for block in problem["blocks"].as_array().unwrap() {
        let id = block["id"].as_str().unwrap();
        scratch.write(&format!("gen/{id}.json"), &report(block).to_string());
    }
}

fn five_transistor(scratch: &Scratch) -> (Json, Json, Placement) {
    let case = repository().join("fixtures/placed-ota");
    let problem = json_of(&case.join("problem.json"));
    let plan = json_of(&case.join("plan.json"));
    write_reports(scratch, &problem);
    let (typed_problem, typed_plan) = typed(&problem, &plan);
    let found: PlaceReport = place(
        &typed_problem,
        &typed_plan,
        &Options {
            seed: 7,
            moves: 20_000,
        },
    )
    .map_err(|e| e.to_string())
    .unwrap();
    let Outcome::Placed { placement, .. } = found.outcome else {
        panic!("{:?}", found.outcome);
    };
    (problem, plan, placement)
}

fn setup_of(setup: &Json) -> ComposeSetup {
    ComposeSetup::from_json(&setup.to_string())
        .map_err(|e| e.to_string())
        .unwrap()
}

fn run(
    scratch: &Scratch,
    problem: &Json,
    plan: &Json,
    placement: &Placement,
    setup: &Json,
) -> Result<ComposeRequest, EmitError> {
    run_routed(scratch, problem, plan, placement, setup, None)
}

fn run_routed(
    scratch: &Scratch,
    problem: &Json,
    plan: &Json,
    placement: &Placement,
    setup: &Json,
    routes: Option<&Routes>,
) -> Result<ComposeRequest, EmitError> {
    let (problem, plan) = typed(problem, plan);
    emit(
        &problem,
        &plan,
        placement,
        &setup_of(setup),
        scratch.path(),
        routes,
    )
}

fn committed_setup() -> Json {
    json_of(&repository().join("fixtures/placed-ota/compose-setup.json"))
}

/// The request's origin of `block`, read back as the database unit count
/// `klt` recovers: `round(um / dbu_um)`.
fn origin(request: &ComposeRequest, block: &str, dbu_um: f64) -> (i64, i64) {
    let point = &request.placement.origins_um[block];
    (
        (point.x / dbu_um).round() as i64,
        (point.y / dbu_um).round() as i64,
    )
}

#[test]
fn a_placement_of_the_five_transistor_case_becomes_the_request() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    let setup = committed_setup();
    let request = run(&scratch, &problem, &plan, &placement, &setup).unwrap();

    assert_eq!(request.schema, "klt.gen_compose.request/1");
    assert_eq!(request.placement.strategy, "explicit");
    assert_eq!(request.placement.order, ["m1", "m2", "m3", "m4", "m5"]);
    assert!(request.options.check_placement);
    assert_eq!(request.options.cell_name, "ota5_placed");
    assert_eq!(request.pdk.variant, "sky130A");
    let mirrored = placement
        .blocks
        .iter()
        .filter(|b| b.orientation != Orientation::None)
        .count();
    assert!(mirrored >= 2, "the placer mirrored a block of each pair");
    for block in &placement.blocks {
        let id = block.id.as_str();
        assert_eq!(origin(&request, id, 0.001), (block.x, block.y), "{id}");
        let oriented = request
            .blocks
            .iter()
            .find(|b| b.id == id)
            .unwrap()
            .orientation;
        assert_eq!(oriented, block.orientation, "{id}");
        let inline = &request
            .blocks
            .iter()
            .find(|b| b.id == id)
            .unwrap()
            .generator_report;
        assert_eq!(inline["cell_name"], id);
        assert_eq!(inline["schema_version"], 1);
    }
    assert_eq!(request.placement.origins_um["m5"].x, 0.125);
    assert_eq!(request.placement.origins_um["m2"].y, 5.09);
    let nets: Vec<(&str, usize)> = request
        .connectivity
        .iter()
        .map(|net| (net.net.as_str(), net.pins.len()))
        .collect();
    assert_eq!(nets, [("VOUT", 2), ("VDD", 2), ("N1", 4), ("TAIL", 3)]);
    assert_eq!(request.pins.len(), 4);
    assert_eq!(request.routing.as_ref().unwrap().width_um, Some(0.17));
}

#[test]
fn the_same_inputs_give_the_same_bytes() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    let setup = committed_setup();
    let first =
        serde_json::to_string_pretty(&run(&scratch, &problem, &plan, &placement, &setup).unwrap())
            .unwrap();
    let second =
        serde_json::to_string_pretty(&run(&scratch, &problem, &plan, &placement, &setup).unwrap())
            .unwrap();
    assert_eq!(first, second);
    assert!(first.contains("\"strategy\": \"explicit\""));
    assert!(first.ends_with("\n}\n") || first.ends_with("\n}"));
}

#[test]
fn a_placement_the_checker_rejects_is_refused_with_its_report() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    let setup = committed_setup();
    let mut moved = serde_json::to_value(&placement).unwrap();
    let x = moved["blocks"][0]["x"].as_i64().unwrap();
    moved["blocks"][0]["x"] = json!(x + 1);
    let moved = Placement::from_json(&moved.to_string()).unwrap();
    let error = run(&scratch, &problem, &plan, &moved, &setup).unwrap_err();
    let EmitError::Violations(report) = &error else {
        panic!("{error:?}");
    };
    assert!(!report.satisfied);
    assert!(report.violation_count >= 1);
    assert!(report
        .violations
        .iter()
        .any(|v| v.kind == Kind::Symmetry && v.constraint.as_deref() == Some("diff")));
}

#[test]
fn intent_the_checker_does_not_verify_is_refused_by_name() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    let setup = committed_setup();
    for (field, value, name) in [
        (
            "rows",
            json!([{"order": ["m1"], "spacing_um": 1.0}]),
            "layout_plan.rows",
        ),
        (
            "abutment",
            json!([{"a": "m1", "b": "m2", "edge": "top", "gap_um": 0.0}]),
            "layout_plan.abutment",
        ),
        (
            "device_groups",
            json!([{"id": "m1", "orientation": "mirror_x"}, {"id": "m2"}, {"id": "m3"}, {"id": "m4"}, {"id": "m5"}]),
            "layout_plan.device_groups.orientation",
        ),
    ] {
        let mut plan = plan.clone();
        plan[field] = value;
        let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
        assert_eq!(error, EmitError::Unchecked(vec![name]), "{name}");
    }
}

#[test]
fn keep_outs_are_refused_while_metal_is_drawn() {
    let scratch = Scratch::new();
    let (mut problem, plan, placement) = five_transistor(&scratch);
    problem["keep_outs"] =
        json!([{"id": "core", "rect": {"x0": 20000, "y0": 20000, "x1": 21000, "y1": 21000}}]);
    let setup = committed_setup();
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert_eq!(error, EmitError::KeepOuts(vec!["core".into()]));
    let mut declare_only = setup;
    declare_only.as_object_mut().unwrap().remove("routing");
    assert!(run(&scratch, &problem, &plan, &placement, &declare_only).is_ok());
}

#[test]
fn routed_net_pairs_are_refused() {
    let scratch = Scratch::new();
    let case = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/route");
    let problem = json_of(&case.join("problem.json"));
    let plan = json_of(&case.join("../plan.json"));
    write_reports(&scratch, &problem);
    let placement = Placement::from_json(&read(&case.join("placement.json"))).unwrap();
    let setup = json!({
        "schema": "analog-pcell.compose_setup/1",
        "pdk": {"variant": "sky130A"},
        "blocks": problem["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| json!({"id": b["id"], "generator_report": format!("gen/{}.json", b["id"].as_str().unwrap())}))
            .collect::<Vec<_>>(),
        "options": {"cell_name": "top", "output": "top.gds"}
    });
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    let EmitError::RoutingPairs(pairs) = error else {
        panic!("{error:?}");
    };
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs[0].a, "dl");
    assert_eq!(pairs[1].b, "sr");
}

#[test]
fn two_layer_routing_constraints_are_refused_while_metal_is_drawn() {
    let scratch = Scratch::new();
    let (mut problem, plan, placement) = five_transistor(&scratch);
    problem["routing"] = json!({
        "layers": [
            {"id": "lower", "width": 1000, "spacing": 2000, "sheet_resistance": 1},
            {"id": "upper", "width": 1000, "spacing": 2000, "sheet_resistance": 1}
        ],
        "via": {"size": 500, "resistance": 1},
        "grid": {"pitch": 3000, "x": 0, "y": 0},
        "pairs": []
    });
    for block in problem["blocks"].as_array_mut().unwrap() {
        block["obstructs"] = json!(["upper"]);
        for pin in block["pins"].as_array_mut().unwrap() {
            pin["layer"] = json!("lower");
        }
    }
    let mut setup = committed_setup();
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert_eq!(error, EmitError::RoutingConstraints);
    assert!(error.to_string().contains("routing.layers"));
    setup.as_object_mut().unwrap().remove("routing");
    assert!(run(&scratch, &problem, &plan, &placement, &setup)
        .unwrap()
        .routing
        .is_none());
}

#[test]
fn an_exact_conversion_between_problem_and_report_grids_preserves_the_request() {
    let scratch = Scratch::new();
    let (mut problem, plan, mut placement) = five_transistor(&scratch);
    let setup = committed_setup();
    let expected = run(&scratch, &problem, &plan, &placement, &setup).unwrap();

    let rescale = |value: &mut Json| {
        let nm = value.as_i64().unwrap();
        assert_eq!(nm % 5, 0);
        *value = json!(nm / 5);
    };
    problem["dbu_nm"] = json!(5);
    rescale(&mut problem["min_spacing"]);
    rescale(&mut problem["spacings"][0]["min"]);
    for block in problem["blocks"].as_array_mut().unwrap() {
        for edge in block["bbox"].as_object_mut().unwrap().values_mut() {
            rescale(edge);
        }
        for pin in block["pins"].as_array_mut().unwrap() {
            rescale(&mut pin["x"]);
            rescale(&mut pin["y"]);
        }
    }
    placement.dbu_nm = 5;
    for block in &mut placement.blocks {
        assert_eq!((block.x % 5, block.y % 5), (0, 0));
        block.x /= 5;
        block.y /= 5;
    }
    for axis in &mut placement.axes {
        assert_eq!(axis.twice_position % 5, 0);
        axis.twice_position /= 5;
    }
    assert_eq!(
        run(&scratch, &problem, &plan, &placement, &setup).unwrap(),
        expected
    );
}

#[test]
fn an_origin_off_the_generator_grid_is_refused() {
    let scratch = Scratch::new();
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [{"id": "a", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}, "pins": []}]
    });
    let plan = json!({"device_groups": [{"id": "a"}]});
    let mut response = report(&problem["blocks"][0]);
    response["dbu_um"] = json!(0.005);
    scratch.write("gen/a.json", &response.to_string());
    let setup = json!({
        "schema": "analog-pcell.compose_setup/1", "pdk": {"variant": "sky130A"},
        "blocks": [{"id": "a", "generator_report": "gen/a.json"}],
        "options": {"cell_name": "top", "output": "top.gds"}
    });
    let mut placement = Placement::from_json(
        r#"{"schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [{"id": "a", "x": -5, "y": 10}]}"#,
    )
    .unwrap();
    let request = run(&scratch, &problem, &plan, &placement, &setup).unwrap();
    assert_eq!(origin(&request, "a", 0.005), (-1, 2));

    placement.blocks[0].y = 11;
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert_eq!(
        error,
        EmitError::DatabaseUnit {
            block: "a".into(),
            axis: "y",
            coordinate: 11,
            report_dbu_um: 0.005,
            problem_dbu_nm: 1
        }
    );
}

#[test]
fn a_footprint_that_differs_from_its_report_is_refused() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    let setup = committed_setup();
    let emit_with = |id: &str, response: &Json| {
        scratch.write(&format!("gen/{id}.json"), &response.to_string());
        let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
        let block = problem["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["id"] == id)
            .unwrap();
        scratch.write(&format!("gen/{id}.json"), &report(block).to_string());
        error
    };

    let mut grown = report(&problem["blocks"][1]);
    grown["bbox_um"]["x1"] = json!(grown["bbox_um"]["x1"].as_f64().unwrap() + 0.001);
    assert_eq!(
        emit_with("m2", &grown),
        EmitError::Footprint {
            block: "m2".into(),
            mismatch: Mismatch::Bbox([-125, -150, 1215, 1970], [-125, -150, 1216, 1970])
        }
    );

    let mut moved = report(&problem["blocks"][2]);
    let port = moved["ports"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["name"] == "U0_G")
        .unwrap();
    port["x_um"] = json!(port["x_um"].as_f64().unwrap() + 0.001);
    assert_eq!(
        emit_with("m3", &moved),
        EmitError::Footprint {
            block: "m3".into(),
            mismatch: Mismatch::Pin("U0_G".into(), (545, 1760), Some((546, 1760)))
        }
    );

    let mut absent = report(&problem["blocks"][3]);
    absent["ports"] = json!(absent["ports"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] != "U0_S")
        .cloned()
        .collect::<Vec<_>>());
    assert_eq!(
        emit_with("m4", &absent),
        EmitError::Footprint {
            block: "m4".into(),
            mismatch: Mismatch::Pin("U0_S".into(), (210, 500), None)
        }
    );
}

#[test]
fn a_report_this_crate_does_not_read_is_refused_by_path() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    let setup = committed_setup();
    let refuse = |id: &str, response: &Json, path: &str| {
        scratch.write(&format!("gen/{id}.json"), &response.to_string());
        let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
        let EmitError::Report {
            block, path: found, ..
        } = &error
        else {
            panic!("{error:?}");
        };
        assert_eq!(block, id);
        assert_eq!(found, path, "{error}");
    };
    for (field, value, path) in [
        ("schema_version", json!(2), "schema_version"),
        ("dbu_um", json!(0.0), "dbu_um"),
    ] {
        let mut response = report(&problem["blocks"][4]);
        response[field] = value;
        refuse("m5", &response, path);
    }
    for field in ["generator", "cell_name", "gds_path"] {
        let mut response = report(&problem["blocks"][0]);
        response.as_object_mut().unwrap().remove(field);
        refuse("m1", &response, field);
        for invalid in [json!(""), json!(123)] {
            response[field] = invalid;
            refuse("m1", &response, field);
        }
    }
    let mut off_grid = report(&problem["blocks"][0]);
    off_grid["bbox_um"]["x0"] = json!(-0.1245);
    refuse("m1", &off_grid, "bbox_um.x0");
    let mut off_grid = report(&problem["blocks"][0]);
    off_grid["ports"][1]["y_um"] = json!(0.5003);
    refuse("m1", &off_grid, "ports[1].y_um");
    let mut no_pdk = report(&problem["blocks"][0]);
    no_pdk.as_object_mut().unwrap().remove("pdk");
    refuse("m1", &no_pdk, ".");
    refuse("m1", &json!(7), ".");

    scratch.write("gen/m1.json", "not json");
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert!(
        matches!(&error, EmitError::Report { block, path, .. } if block == "m1" && path == "."),
        "{error:?}"
    );

    std::fs::remove_file(scratch.path().join("gen/m1.json")).unwrap();
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    let EmitError::Input(e) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(e.document, Document::ComposeSetup);
    assert_eq!(e.path, "blocks[0].generator_report");
    assert!(e.message.contains("gen/m1.json"), "{}", e.message);
}

#[test]
fn a_port_used_only_by_a_label_is_checked_against_the_generator_grid() {
    let scratch = Scratch::new();
    let (mut problem, plan, placement) = five_transistor(&scratch);
    let mut response = report(&problem["blocks"][0]);
    problem["blocks"][0]["pins"]
        .as_array_mut()
        .unwrap()
        .retain(|pin| pin["name"] != "U0_G");
    let setup = committed_setup();
    assert!(run(&scratch, &problem, &plan, &placement, &setup).is_ok());

    response["ports"][2]["x_um"] = json!(0.5455);
    scratch.write("gen/m1.json", &response.to_string());
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert!(
        matches!(&error, EmitError::Report { block, path, .. }
        if block == "m1" && path == "ports[2].x_um"),
        "{error:?}"
    );
}

#[test]
fn a_report_against_another_variant_is_refused() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    let setup = committed_setup();
    let mut other = report(&problem["blocks"][3]);
    other["pdk"]["variant"] = json!("gf180mcuC");
    scratch.write("gen/m4.json", &other.to_string());
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert_eq!(
        error,
        EmitError::Variant {
            block: "m4".into(),
            report: "gf180mcuC".into(),
            setup: "sky130A".into()
        }
    );
}

#[test]
fn a_label_naming_no_port_or_a_routed_port_is_refused() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    let mut setup = committed_setup();
    setup["pins"][0]["port"] = json!("U0_X");
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert_eq!(
        error,
        EmitError::UnknownPort {
            net: "VINP".into(),
            block: "m1".into(),
            port: "U0_X".into()
        }
    );
    let mut setup = committed_setup();
    setup["pins"][0] = json!({"net": "X", "block": "m1", "port": "U0_D"});
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert_eq!(
        error,
        EmitError::LabelOnNet {
            label: "X".into(),
            net: "N1".into(),
            block: "m1".into(),
            port: "U0_D".into()
        }
    );
}

#[test]
fn labels_cannot_share_a_net_name_with_each_other_or_with_problem_nets() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    for name in ["VINP", "VDD"] {
        let mut setup = committed_setup();
        setup["pins"][1]["net"] = json!(name);
        let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
        let EmitError::Input(error) = error else {
            panic!("{error:?}");
        };
        assert_eq!(error.document, Document::ComposeSetup);
        assert_eq!(error.path, "pins[1].net");
        assert_eq!(error.message, format!("duplicate \"{name}\""));
    }
}

#[test]
fn an_empty_checked_placement_cannot_be_composed() {
    let scratch = Scratch::new();
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json", "blocks": []
    });
    let plan = json!({"device_groups": []});
    let placement = Placement::from_json(
        r#"{"schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": []}"#,
    )
    .unwrap();
    let (checked_problem, checked_plan) = typed(&problem, &plan);
    assert!(
        analog_pcell::check(&checked_problem, &checked_plan, &placement)
            .unwrap()
            .satisfied
    );
    let setup = json!({
        "schema": "analog-pcell.compose_setup/1", "pdk": {"variant": "sky130A"},
        "blocks": [], "options": {"cell_name": "top", "output": "top.gds"}
    });
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert!(
        matches!(&error, EmitError::Input(e)
        if e.document == Document::ComposeSetup && e.path == "blocks"),
        "{error:?}"
    );
}

#[test]
fn a_setup_that_disagrees_with_the_problem_is_refused_by_path() {
    let scratch = Scratch::new();
    let (problem, plan, placement) = five_transistor(&scratch);
    let refuse = |change: &dyn Fn(&mut Json), path: &str| {
        let mut setup = committed_setup();
        change(&mut setup);
        let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
        let EmitError::Input(e) = &error else {
            panic!("{error:?}");
        };
        assert_eq!(e.document, Document::ComposeSetup, "{error}");
        assert_eq!(e.path, path, "{error}");
    };
    refuse(
        &|s| s["schema"] = json!("analog-pcell.compose_setup/2"),
        "schema",
    );
    refuse(
        &|s| {
            s["blocks"].as_array_mut().unwrap().pop();
        },
        "blocks",
    );
    refuse(
        &|s| {
            s["blocks"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id": "m6", "generator_report": "gen/m6.json"}))
        },
        "blocks[5]",
    );
    refuse(
        &|s| {
            s["blocks"][0]
                .as_object_mut()
                .unwrap()
                .remove("generator_report");
        },
        "blocks[0].generator_report",
    );
    refuse(
        &|s| s["blocks"][0]["generator_report"] = json!(""),
        "blocks[0].generator_report",
    );
    refuse(&|s| s["blocks"][0]["id"] = json!("m2"), "blocks[1]");
    refuse(
        &|s| s["options"]["cell_name"] = json!(""),
        "options.cell_name",
    );
    refuse(&|s| s["options"]["output"] = json!(""), "options.output");
    refuse(
        &|s| s["routing"]["width_um"] = json!(0.0),
        "routing.width_um",
    );
    refuse(
        &|s| s["routing"]["layer_role"] = json!(""),
        "routing.layer_role",
    );
    refuse(&|s| s["pdk"]["variant"] = json!(""), "pdk.variant");
    refuse(
        &|s| {
            s["pins"]
                .as_array_mut()
                .unwrap()
                .push(json!({"net": "VSS2", "block": "m5", "port": "U0_S"}));
        },
        "pins[4]",
    );
    refuse(&|s| s["pins"][0]["block"] = json!("m9"), "pins[0].block");
    refuse(&|s| s["pins"][0]["net"] = json!(""), "pins[0].net");
    let mut unknown = committed_setup();
    unknown["colour"] = json!("red");
    let error = ComposeSetup::from_json(&unknown.to_string()).unwrap_err();
    assert_eq!(
        (error.document, error.path.as_str()),
        (Document::ComposeSetup, "colour")
    );
}

#[test]
fn a_variant_bearing_block_takes_the_response_of_its_selected_shape() {
    let scratch = Scratch::new();
    let plan = json!({"device_groups": [{"id": "a"}, {"id": "b"}]});
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [
            {"id": "a", "variants": [
                {"variant_id": "tall", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 20}, "pins": [{"name": "p", "x": 5, "y": 5}]},
                {"variant_id": "wide", "bbox": {"x0": 0, "y0": 0, "x1": 20, "y1": 10}, "pins": [{"name": "p", "x": 5, "y": 5}]}
            ]},
            {"id": "b", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}, "pins": [{"name": "q", "x": 5, "y": 5}]}
        ],
        "nets": [{"name": "n", "pins": [{"block": "a", "pin": "p"}, {"block": "b", "pin": "q"}]}]
    });
    let shape = |variant: &str| {
        let found = problem["blocks"][0]["variants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["variant_id"] == variant)
            .unwrap();
        json!({"id": "a", "bbox": found["bbox"], "pins": found["pins"]})
    };
    let mut tall = report(&shape("tall"));
    tall["bbox_um"] = json!({"x0": 0.0, "y0": 0.0, "x1": 0.01, "y1": 0.02});
    tall["cell_name"] = json!("a_tall");
    tall["gds_path"] = json!("a_tall.gds");
    scratch.write("gen/a-tall.json", &tall.to_string());
    let mut wide = report(&shape("wide"));
    wide["bbox_um"] = json!({"x0": 0.0, "y0": 0.0, "x1": 0.02, "y1": 0.01});
    wide["cell_name"] = json!("a_wide");
    wide["gds_path"] = json!("a_wide.gds");
    scratch.write("gen/a-wide.json", &wide.to_string());
    scratch.write("gen/b.json", &report(&problem["blocks"][1]).to_string());
    let placement = Placement::from_json(
        r#"{"schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [{"id": "a", "x": 0, "y": 0, "variant_id": "wide"}, {"id": "b", "x": 0, "y": 20000}]}"#,
    )
    .unwrap();
    let setup = json!({
        "schema": "analog-pcell.compose_setup/1", "pdk": {"variant": "sky130A"},
        "blocks": [
            {"id": "a", "variants": [
                {"variant_id": "tall", "generator_report": "gen/a-tall.json"},
                {"variant_id": "wide", "generator_report": "gen/a-wide.json"}
            ]},
            {"id": "b", "generator_report": "gen/b.json"}
        ],
        "options": {"cell_name": "top", "output": "top.gds"}
    });
    let request = run(&scratch, &problem, &plan, &placement, &setup).unwrap();
    assert_eq!(request.blocks[0].generator_report["cell_name"], "a_wide");
    assert_eq!(
        request.blocks[0].generator_report["gds_path"],
        scratch.path().join("gen/a_wide.gds").to_str().unwrap()
    );
    assert_eq!(origin(&request, "b", 0.001), (0, 20000));

    let mut missing = setup.clone();
    missing["blocks"][0]["variants"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    let error = run(&scratch, &problem, &plan, &placement, &missing).unwrap_err();
    let EmitError::Input(e) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(e.path, "blocks[0].variants");
    let mut unknown = setup.clone();
    unknown["blocks"][0]["variants"][1]["variant_id"] = json!("square");
    let error = run(&scratch, &problem, &plan, &placement, &unknown).unwrap_err();
    let EmitError::Input(e) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(e.path, "blocks[0].variants[1].variant_id");
    let mut rigid = setup.clone();
    rigid["blocks"][1] =
        json!({"id": "b", "variants": [{"variant_id": "wide", "generator_report": "gen/b.json"}]});
    let error = run(&scratch, &problem, &plan, &placement, &rigid).unwrap_err();
    let EmitError::Input(e) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(e.path, "blocks[1].generator_report");
}

fn command(
    scratch: &Scratch,
    problem: &Json,
    placement: &Placement,
    setup: &Json,
) -> (Output, PathBuf) {
    let case = repository().join("fixtures/placed-ota");
    std::fs::copy(case.join("plan.json"), scratch.path().join("plan.json")).unwrap();
    scratch.write("problem.json", &problem.to_string());
    scratch.write("placement.json", &placement_json(placement));
    scratch.write("compose-setup.json", &setup.to_string());
    let output = scratch.path().join("build/compose-request.json");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    let emit_cwd = scratch.path().join("emit-cwd");
    std::fs::create_dir_all(&emit_cwd).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
        .current_dir(emit_cwd)
        .arg("emit")
        .arg("--problem")
        .arg(scratch.path().join("problem.json"))
        .arg("--placement")
        .arg(scratch.path().join("placement.json"))
        .arg("--setup")
        .arg(scratch.path().join("compose-setup.json"))
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    (run, output)
}

fn placement_json(placement: &Placement) -> String {
    serde_json::to_string(placement).unwrap()
}

#[test]
fn the_command_writes_a_request_or_nothing() {
    let scratch = Scratch::new();
    let (problem, _, placement) = five_transistor(&scratch);
    let (done, output) = command(&scratch, &problem, &placement, &committed_setup());
    assert_eq!(done.status.code(), Some(0), "{done:?}");
    let text = read(&output);
    let request: Json = serde_json::from_str(&text).unwrap();
    assert_eq!(request["schema"], "klt.gen_compose.request/1");
    assert_eq!(request["options"]["check_placement"], true);
    assert!(
        (request["placement"]["origins_um"]["m5"]["x"]
            .as_f64()
            .unwrap()
            - 0.125)
            .abs()
            < 1e-12
    );
    std::fs::remove_file(&output).unwrap();

    let mut moved = serde_json::to_value(&placement).unwrap();
    moved["blocks"][1]["y"] = json!(moved["blocks"][1]["y"].as_i64().unwrap() + 5);
    let (done, refused) = command(
        &scratch,
        &problem,
        &Placement::from_json(&moved.to_string()).unwrap(),
        &committed_setup(),
    );
    assert_eq!(done.status.code(), Some(1), "{done:?}");
    let report: Json = serde_json::from_slice(&done.stdout).unwrap();
    assert_eq!(report["schema"], "analog-pcell.check/1");
    assert_eq!(report["satisfied"], false);
    assert!(!refused.exists(), "no request was written");

    let mut setup = committed_setup();
    setup["blocks"].as_array_mut().unwrap().pop();
    let (done, refused) = command(&scratch, &problem, &placement, &setup);
    assert_eq!(done.status.code(), Some(2), "{done:?}");
    let stderr = String::from_utf8(done.stderr).unwrap();
    assert!(
        stderr.contains("compose setup: blocks: no entry for block \"m5\""),
        "{stderr}"
    );
    assert!(!refused.exists(), "no request was written");
    assert!(done.stdout.is_empty());
}

#[test]
fn each_inlined_stream_resolves_from_an_unrelated_consumer_directory() {
    let scratch = Scratch::new();
    let (problem, _, placement) = five_transistor(&scratch);
    scratch.write("gen/m1.gds", "stream beside report m1");
    scratch.write("streams/m2.gds", "stream at absolute path for m2");
    let absolute = scratch.path().join("streams/m2.gds");
    let mut response = json_of(&scratch.path().join("gen/m2.json"));
    response["gds_path"] = json!(absolute);
    scratch.write("gen/m2.json", &response.to_string());
    let (done, output) = command(&scratch, &problem, &placement, &committed_setup());
    assert_eq!(done.status.code(), Some(0), "{done:?}");
    let request = json_of(&output);

    let consumer = scratch.path().join("compose-cwd");
    scratch.write("compose-cwd/m1.gds", "another stream with the same name");
    let read_stream = |index: usize| {
        let path = Path::new(
            request["blocks"][index]["generator_report"]["gds_path"]
                .as_str()
                .unwrap(),
        );
        assert!(path.is_absolute());
        read(&consumer.join(path))
    };
    assert_eq!(read_stream(0), "stream beside report m1");
    assert_eq!(read_stream(1), "stream at absolute path for m2");
}

#[test]
fn a_typed_error_names_what_it_refused() {
    let show = |error: EmitError| error.to_string();
    assert!(show(EmitError::KeepOuts(vec!["core".into()])).contains("core"));
    assert!(show(EmitError::Unchecked(vec!["layout_plan.rows"])).contains("layout_plan.rows"));
    assert!(show(EmitError::DatabaseUnit {
        block: "m1".into(),
        axis: "x",
        coordinate: 3,
        report_dbu_um: 0.005,
        problem_dbu_nm: 1
    })
    .contains("m1"));
}

/// The committed routed case: placed, routed, and its routes document.
fn routed_pair(scratch: &Scratch) -> (Json, Json, Placement, Routes) {
    let case = repository().join("fixtures/routed-pair");
    let problem = json_of(&case.join("problem.json"));
    let plan = json_of(&case.join("plan.json"));
    write_reports(scratch, &problem);
    let (typed_problem, typed_plan) = typed(&problem, &plan);
    let found: PlaceReport = place(
        &typed_problem,
        &typed_plan,
        &Options {
            seed: 7,
            moves: 20_000,
        },
    )
    .map_err(|e| e.to_string())
    .unwrap();
    let Outcome::Placed { placement, .. } = found.outcome else {
        panic!("{:?}", found.outcome);
    };
    let report = route(&typed_problem, &typed_plan, &placement)
        .map_err(|e| e.to_string())
        .unwrap();
    let RouteOutcome::Routed { routes, pairs, .. } = report.outcome else {
        panic!("{:?}", report.outcome);
    };
    assert!(pairs.iter().any(|p| p.mirrored), "a pair is mirrored");
    (problem, plan, placement, routes)
}

fn routed_setup() -> Json {
    json_of(&repository().join("fixtures/routed-pair/compose-setup.json"))
}

fn json_text(text: &str) -> Json {
    serde_json::from_str(text).unwrap()
}

fn waypoint(x: f64, y: f64) -> Waypoint {
    Waypoint {
        x,
        y,
        layer_role: None,
    }
}

#[test]
fn the_routed_case_hands_its_routes_to_klt_as_waypoints() {
    let scratch = Scratch::new();
    let (problem, plan, placement, routes) = routed_pair(&scratch);
    let setup = routed_setup();
    let request = run_routed(&scratch, &problem, &plan, &placement, &setup, Some(&routes)).unwrap();

    assert_eq!(
        request.routing,
        Some(ComposeRouting {
            layer_role: Some("metal2".into()),
            width_um: Some(0.17),
            layers: None,
        })
    );
    let nets: Vec<&str> = request
        .connectivity
        .iter()
        .map(|n| n.net.as_str())
        .collect();
    assert_eq!(nets, ["TAILP", "TAILN", "VBIAS", "VSS"]);
    for net in &request.connectivity {
        assert_eq!(net.layer_role.as_deref(), Some("metal2"), "{}", net.net);
        assert_eq!(net.width_um, Some(0.17), "{}", net.net);
        assert!(net.legs.is_empty(), "{}", net.net);
        assert_eq!(net.waypoints_um.len(), 2, "{}", net.net);
    }
    assert_eq!(
        request.connectivity[0].waypoints_um,
        [waypoint(-0.995, -1.605), waypoint(0.345, -1.605)]
    );
    let written = serde_json::to_value(&request).unwrap();
    assert_eq!(
        written["connectivity"][0]["waypoints_um"],
        json_text("[[-0.995, -1.605], [0.345, -1.605]]")
    );
    assert!(written["connectivity"][0].get("legs").is_none());
    assert_eq!(
        written["routing"],
        json!({"layer_role": "metal2", "width_um": 0.17})
    );

    // TAILN is the mirror image of TAILP about the axis at x = 1.685 um.
    let (a, b) = (
        &request.connectivity[0].waypoints_um,
        &request.connectivity[1].waypoints_um,
    );
    for (p, q) in a.iter().zip(b) {
        assert!((2.0 * 1.685 - p.x - q.x).abs() < 1e-12 && p.y == q.y);
    }
}

#[test]
fn the_routed_case_without_its_routes_is_refused_as_before() {
    let scratch = Scratch::new();
    let (problem, plan, placement, _routes) = routed_pair(&scratch);
    let error = run(&scratch, &problem, &plan, &placement, &routed_setup()).unwrap_err();
    let EmitError::Input(e) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(
        (e.document, e.path.as_str()),
        (Document::ComposeSetup, "routing.layers")
    );

    let mut plain = routed_setup();
    plain["routing"] = json!({"layer_role": "metal2", "width_um": 0.17});
    let error = run(&scratch, &problem, &plan, &placement, &plain).unwrap_err();
    let EmitError::RoutingPairs(pairs) = error else {
        panic!("{error:?}");
    };
    assert_eq!(pairs.len(), 2);
}

#[test]
fn a_net_of_the_problem_without_a_route_is_refused_by_name() {
    let scratch = Scratch::new();
    let (problem, plan, placement, routes) = routed_pair(&scratch);
    let without: Routes = serde_json::from_value(json!({
        "schema": "analog-pcell.routes/1", "dbu_nm": 1,
        "nets": routes.nets.iter().filter(|r| r.name != "VSS").map(|r| serde_json::to_value(r).unwrap()).collect::<Vec<_>>()
    }))
    .unwrap();
    let error = run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &routed_setup(),
        Some(&without),
    )
    .unwrap_err();
    assert_eq!(error, EmitError::UnroutedNets(vec!["VSS".into()]));
    assert!(error.to_string().contains("VSS"));
}

#[test]
fn routes_the_checker_rejects_are_refused_with_its_report() {
    let scratch = Scratch::new();
    let (problem, plan, placement, mut routes) = routed_pair(&scratch);
    routes
        .nets
        .iter_mut()
        .find(|route| route.name == "TAILP")
        .unwrap()
        .segments[0]
        .x1 -= 335;
    let error = run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &routed_setup(),
        Some(&routes),
    )
    .unwrap_err();
    let EmitError::RouteViolations(report) = &error else {
        panic!("{error:?}");
    };
    assert!(!report.satisfied);
    assert!(report
        .defects
        .iter()
        .any(|d| matches!(d, Defect::Open { net, .. } if net == "TAILP")));
}

#[test]
fn the_setup_names_a_distinct_role_for_every_routing_layer() {
    let scratch = Scratch::new();
    let (problem, plan, placement, routes) = routed_pair(&scratch);
    let layers = |entries: Json| {
        let mut setup = routed_setup();
        setup["routing"] = json!({"layers": entries});
        setup
    };
    let refused = |setup: &Json| {
        let error =
            run_routed(&scratch, &problem, &plan, &placement, setup, Some(&routes)).unwrap_err();
        let EmitError::Input(e) = error else {
            panic!("{error:?}");
        };
        (e.document, e.path)
    };
    assert_eq!(
        refused(&layers(json!([{"layer": "li1", "layer_role": "metal"}]))),
        (Document::ComposeSetup, "routing.layers".into())
    );
    assert_eq!(
        refused(&layers(json!([
            {"layer": "li1", "layer_role": "metal"},
            {"layer": "li", "layer_role": "metal2"}
        ]))),
        (Document::ComposeSetup, "routing.layers[1].layer".into())
    );
    assert_eq!(
        refused(&layers(json!([
            {"layer": "li1", "layer_role": "metal"},
            {"layer": "met1", "layer_role": "metal"}
        ]))),
        (
            Document::ComposeSetup,
            "routing.layers[1].layer_role".into()
        )
    );
    assert_eq!(
        refused(&layers(json!([
            {"layer": "li1", "layer_role": "metal"},
            {"layer": "li1", "layer_role": "metal2"}
        ]))),
        (Document::ComposeSetup, "routing.layers[1].layer".into())
    );
    assert_eq!(
        refused(&layers(json!([]))),
        (Document::ComposeSetup, "routing.layers".into())
    );
    let mut both = routed_setup();
    both["routing"]["layer_role"] = json!("metal");
    assert_eq!(refused(&both), (Document::ComposeSetup, "routing".into()));
    assert!(run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &layers(json!([
            {"layer": "met1", "layer_role": "metal2"},
            {"layer": "li1", "layer_role": "metal"}
        ])),
        Some(&routes)
    )
    .is_ok());
}

/// A hand-drawn case: three blocks whose net joins a west pin, an east pin
/// and a north pin, routed as a T on the upper layer.
fn tee(scratch: &Scratch) -> (Json, Json, Placement, Routes) {
    let pins = json!([
        {"name": "W", "x": 0, "y": 50, "layer": "l1"},
        {"name": "E", "x": 100, "y": 50, "layer": "l1"},
        {"name": "N", "x": 50, "y": 100, "layer": "l1"}
    ]);
    let block = |id: &str| json!({"id": id, "bbox": {"x0": 0, "y0": 0, "x1": 100, "y1": 100}, "obstructs": [], "pins": pins});
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": [block("a"), block("b"), block("c")],
        "min_spacing": 20,
        "nets": [{"name": "N", "pins": [{"block": "a", "pin": "E"}, {"block": "b", "pin": "W"}, {"block": "c", "pin": "N"}]}],
        "routing": {
            "layers": [
                {"id": "l1", "width": 10, "spacing": 1, "sheet_resistance": 1},
                {"id": "l2", "width": 10, "spacing": 1, "sheet_resistance": 1}
            ],
            "via": {"size": 5, "resistance": 1},
            "grid": {"pitch": 20, "x": 0, "y": 0},
            "pairs": []
        }
    });
    let plan = json!({"device_groups": [{"id": "a"}, {"id": "b"}, {"id": "c"}]});
    write_reports(scratch, &problem);
    let placement = Placement::from_json(
        r#"{"schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": [
            {"id": "a", "x": 0, "y": 0}, {"id": "b", "x": 300, "y": 0}, {"id": "c", "x": 100, "y": 200}]}"#,
    )
    .unwrap();
    let routes = tee_routes(&[
        json!({"layer": "l2", "x0": 100, "y0": 50, "x1": 300, "y1": 50}),
        json!({"layer": "l2", "x0": 200, "y0": 50, "x1": 200, "y1": 300}),
        json!({"layer": "l2", "x0": 150, "y0": 300, "x1": 200, "y1": 300}),
    ]);
    (problem, plan, placement, routes)
}

fn tee_routes(segments: &[Json]) -> Routes {
    routes_of(segments, &[[100, 50], [300, 50], [150, 300]])
}

fn routes_of(segments: &[Json], vias: &[[i64; 2]]) -> Routes {
    let nets = json!([{
        "name": "N",
        "segments": segments,
        "vias": vias.iter().map(|[x, y]| json!({"x": x, "y": y})).collect::<Vec<_>>(),
    }]);
    serde_json::from_value(json!({"schema": "analog-pcell.routes/1", "dbu_nm": 1, "nets": nets}))
        .unwrap()
}

fn tee_setup() -> Json {
    let blocks: Vec<Json> = ["a", "b", "c"]
        .iter()
        .map(|id| json!({"id": id, "generator_report": format!("gen/{id}.json")}))
        .collect();
    json!({
        "schema": "analog-pcell.compose_setup/1", "pdk": {"variant": "sky130A"},
        "blocks": blocks,
        "routing": {"layers": [{"layer": "l1", "layer_role": "metal"}, {"layer": "l2", "layer_role": "metal2"}]},
        "options": {"cell_name": "top", "output": "top.gds"}
    })
}

#[test]
fn a_larger_net_becomes_named_legs_between_its_pins() {
    let scratch = Scratch::new();
    let (problem, plan, placement, routes) = tee(&scratch);
    let request = run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &tee_setup(),
        Some(&routes),
    )
    .unwrap();
    let [net] = request.connectivity.as_slice() else {
        panic!("{:?}", request.connectivity);
    };
    assert!(net.layer_role.is_none() && net.width_um.is_none() && net.waypoints_um.is_empty());
    let pins = |block: &str, port: &str| analog_pcell::PortRef {
        block: block.into(),
        port: port.into(),
    };
    assert_eq!(
        net.legs,
        [
            Leg {
                from_pin: pins("a", "E"),
                to_pin: pins("b", "W"),
                layer_role: "metal2".into(),
                width_um: 0.01,
                waypoints_um: vec![waypoint(0.1, 0.05), waypoint(0.3, 0.05)],
            },
            Leg {
                from_pin: pins("a", "E"),
                to_pin: pins("c", "N"),
                layer_role: "metal2".into(),
                width_um: 0.01,
                waypoints_um: vec![
                    waypoint(0.1, 0.05),
                    waypoint(0.2, 0.05),
                    waypoint(0.2, 0.3),
                    waypoint(0.15, 0.3),
                ],
            }
        ]
    );
}

#[test]
fn a_layer_change_inside_a_leg_is_a_plane_bearing_waypoint() {
    let scratch = Scratch::new();
    let (problem, plan, placement, _) = tee(&scratch);
    let routes = routes_of(
        &[
            json!({"layer": "l2", "x0": 100, "y0": 50, "x1": 300, "y1": 50}),
            json!({"layer": "l2", "x0": 200, "y0": 50, "x1": 200, "y1": 300}),
            json!({"layer": "l1", "x0": 150, "y0": 300, "x1": 200, "y1": 300}),
        ],
        &[[100, 50], [300, 50], [200, 300]],
    );
    let request = run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &tee_setup(),
        Some(&routes),
    )
    .unwrap();
    assert_eq!(
        request.connectivity[0].legs[1].waypoints_um,
        [
            waypoint(0.1, 0.05),
            waypoint(0.2, 0.05),
            Waypoint {
                x: 0.2,
                y: 0.3,
                layer_role: Some("metal".into()),
            },
            waypoint(0.15, 0.3),
        ]
    );
    let written = serde_json::to_value(&request).unwrap();
    assert_eq!(
        written["connectivity"][0]["legs"][1]["waypoints_um"],
        json_text("[[0.1, 0.05], [0.2, 0.05], [0.2, 0.3, \"metal\"], [0.15, 0.3]]")
    );
}

#[test]
fn a_route_the_legs_cannot_draw_is_refused_naming_the_net_and_what_is_wrong() {
    let scratch = Scratch::new();
    let (problem, plan, placement, _) = tee(&scratch);
    let wire = |layer: &str, x0: i64, y0: i64, x1: i64, y1: i64, width: Option<i64>| {
        let mut s = json!({"layer": layer, "x0": x0, "y0": y0, "x1": x1, "y1": y1});
        if let Some(width) = width {
            s["width"] = json!(width);
        }
        s
    };
    let refused = |segments: &[Json]| {
        let routes = tee_routes(segments);
        let error = run_routed(
            &scratch,
            &problem,
            &plan,
            &placement,
            &tee_setup(),
            Some(&routes),
        )
        .unwrap_err();
        let EmitError::Route { net, problem } = error else {
            panic!("{error:?}");
        };
        assert_eq!(net, "N");
        problem
    };
    let trunk = [
        wire("l2", 100, 50, 300, 50, None),
        wire("l2", 200, 50, 200, 300, None),
        wire("l2", 150, 300, 200, 300, None),
    ];
    let mut dangling = trunk.to_vec();
    dangling.push(wire("l2", 250, 50, 250, 100, None));
    assert_eq!(
        refused(&dangling),
        RouteProblem::OffPath(Point { x: 250, y: 100 })
    );

    let mut spare_via = tee_routes(&trunk);
    spare_via.nets[0].vias[0].count = 2;
    let error = run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &tee_setup(),
        Some(&spare_via),
    )
    .unwrap_err();
    assert_eq!(
        error,
        EmitError::Route {
            net: "N".into(),
            problem: RouteProblem::ViaRow {
                at: Point { x: 100, y: 50 },
                count: 2,
            },
        }
    );

    let mut looped = trunk.to_vec();
    looped.extend([
        wire("l2", 100, 50, 100, 100, None),
        wire("l2", 100, 100, 300, 100, None),
        wire("l2", 300, 50, 300, 100, None),
    ]);
    assert_eq!(
        refused(&looped),
        RouteProblem::Loop(Point { x: 200, y: 100 })
    );

    let mut widths = trunk.clone();
    widths[1] = wire("l2", 200, 50, 200, 300, Some(20));
    assert_eq!(
        refused(&widths),
        RouteProblem::Widths {
            a: ("l2".into(), 10),
            b: ("l2".into(), 20),
        }
    );

    // The wire touches the first pin's edge without running through it.
    let mut grazing = tee_routes(&[
        wire("l2", 100, 55, 300, 55, None),
        wire("l2", 300, 50, 300, 55, None),
        wire("l2", 200, 55, 200, 300, None),
        wire("l2", 150, 300, 200, 300, None),
    ]);
    grazing.nets[0].vias[0] = analog_pcell::ViaChange {
        x: 100,
        y: 55,
        count: 1,
    };
    let error = run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &tee_setup(),
        Some(&grazing),
    )
    .unwrap_err();
    assert_eq!(
        error,
        EmitError::Route {
            net: "N".into(),
            problem: RouteProblem::OffPin {
                block: "a".into(),
                port: "E".into(),
            },
        }
    );
}

#[test]
fn a_point_or_width_off_the_generator_grid_is_refused() {
    let scratch = Scratch::new();
    let (mut problem, plan, placement, _) = tee(&scratch);
    for block in problem["blocks"].as_array_mut().unwrap() {
        let mut response = report(block);
        response["dbu_um"] = json!(0.005);
        scratch.write(
            &format!("gen/{}.json", block["id"].as_str().unwrap()),
            &response.to_string(),
        );
    }
    problem["routing"]["layers"][0]["width"] = json!(17);
    problem["routing"]["layers"][1]["width"] = json!(17);
    let routes = tee_routes(&[
        json!({"layer": "l2", "x0": 100, "y0": 50, "x1": 300, "y1": 50}),
        json!({"layer": "l2", "x0": 200, "y0": 50, "x1": 200, "y1": 300}),
        json!({"layer": "l2", "x0": 150, "y0": 300, "x1": 200, "y1": 300}),
    ]);
    let error = run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &tee_setup(),
        Some(&routes),
    )
    .unwrap_err();
    assert_eq!(
        error,
        EmitError::Route {
            net: "N".into(),
            problem: RouteProblem::Grid {
                what: "width",
                block: "a".into(),
                coordinate: 17,
                report_dbu_um: 0.005,
                problem_dbu_nm: 1,
            },
        }
    );

    problem["routing"]["layers"][0]["width"] = json!(10);
    problem["routing"]["layers"][1]["width"] = json!(10);
    // A corner of the route is off the grid, the pins on it.
    let routes = tee_routes(&[
        json!({"layer": "l2", "x0": 100, "y0": 50, "x1": 300, "y1": 50}),
        json!({"layer": "l2", "x0": 203, "y0": 50, "x1": 203, "y1": 300}),
        json!({"layer": "l2", "x0": 150, "y0": 300, "x1": 203, "y1": 300}),
    ]);
    let error = run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &tee_setup(),
        Some(&routes),
    )
    .unwrap_err();
    assert_eq!(
        error,
        EmitError::Route {
            net: "N".into(),
            problem: RouteProblem::Grid {
                what: "waypoint x",
                block: "a".into(),
                coordinate: 203,
                report_dbu_um: 0.005,
                problem_dbu_nm: 1,
            },
        }
    );
}

#[test]
fn a_typed_error_names_the_net_of_a_route_it_refused() {
    let show = |problem: RouteProblem| {
        EmitError::Route {
            net: "N".into(),
            problem,
        }
        .to_string()
    };
    assert!(show(RouteProblem::OffPath(Point { x: 3, y: 4 })).contains("(3, 4)"));
    assert!(show(RouteProblem::OffPin {
        block: "a".into(),
        port: "E".into(),
    })
    .contains("a.E"));
    assert!(show(RouteProblem::Coincident {
        block: "a".into(),
        port: "E2".into(),
    })
    .contains("a.E2"));
    assert!(show(RouteProblem::ViaRow {
        at: Point { x: 3, y: 4 },
        count: 2,
    })
    .contains("2 via squares"));
    assert!(show(RouteProblem::Widths {
        a: ("l1".into(), 10),
        b: ("l2".into(), 20),
    })
    .contains("\"l2\""));
}

#[test]
fn the_command_hands_routes_over_or_prints_the_report_of_the_routes_it_refuses() {
    let scratch = Scratch::new();
    let (problem, _, placement, mut routes) = routed_pair(&scratch);
    let case = repository().join("fixtures/routed-pair");
    std::fs::copy(case.join("plan.json"), scratch.path().join("plan.json")).unwrap();
    scratch.write("problem.json", &problem.to_string());
    scratch.write("placement.json", &placement_json(&placement));
    scratch.write("compose-setup.json", &routed_setup().to_string());
    let output = scratch.path().join("build/compose-request.json");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    let run = |routes: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_analog-pcell"));
        command
            .current_dir(scratch.path())
            .arg("emit")
            .arg("--problem")
            .arg("problem.json")
            .arg("--placement")
            .arg("placement.json")
            .arg("--setup")
            .arg("compose-setup.json")
            .arg("--output")
            .arg(&output);
        if let Some(routes) = routes {
            command.arg("--routes").arg(routes);
        }
        command.output().unwrap()
    };
    scratch.write("routes.json", &serde_json::to_string(&routes).unwrap());
    let done = run(Some("routes.json"));
    assert_eq!(done.status.code(), Some(0), "{done:?}");
    let request: Json = serde_json::from_str(&read(&output)).unwrap();
    assert_eq!(
        request["connectivity"][2]["waypoints_um"],
        json!([[0.68, -0.6], [2.69, -0.6]])
    );
    std::fs::remove_file(&output).unwrap();

    routes
        .nets
        .iter_mut()
        .find(|route| route.name == "TAILP")
        .unwrap()
        .segments[0]
        .x1 -= 335;
    scratch.write("routes.json", &serde_json::to_string(&routes).unwrap());
    let done = run(Some("routes.json"));
    assert_eq!(done.status.code(), Some(1), "{done:?}");
    let report: Json = serde_json::from_slice(&done.stdout).unwrap();
    assert_eq!(report["schema"], "analog-pcell.route_check/1");
    assert_eq!(report["satisfied"], false);
    assert!(!output.exists(), "no request was written");
}

#[test]
fn the_routers_routes_of_unpaired_nets_are_handed_over() {
    let scratch = Scratch::new();
    let (mut problem, plan, placement, _) = tee(&scratch);
    problem["outline"] = json!({"x0": 0, "y0": 0, "x1": 400, "y1": 320});
    problem["routing"]["grid"]["pitch"] = json!(50);
    problem["routing"]["route_unpaired"] = json!(true);
    problem["nets"].as_array_mut().unwrap().push(
        json!({"name": "M", "pins": [{"block": "a", "pin": "N"}, {"block": "b", "pin": "N"}]}),
    );
    let (typed_problem, typed_plan) = typed(&problem, &plan);
    let report = route(&typed_problem, &typed_plan, &placement)
        .map_err(|e| e.to_string())
        .unwrap();
    let RouteOutcome::Routed { routes, .. } = report.outcome else {
        panic!("{:?}", report.outcome);
    };
    let request = run_routed(
        &scratch,
        &problem,
        &plan,
        &placement,
        &tee_setup(),
        Some(&routes),
    )
    .unwrap();
    let [tree, two] = request.connectivity.as_slice() else {
        panic!("{:?}", request.connectivity);
    };
    assert_eq!((tree.net.as_str(), two.net.as_str()), ("N", "M"));
    assert!(!tree.legs.is_empty() && tree.waypoints_um.is_empty());
    assert!(two.legs.is_empty() && !two.waypoints_um.is_empty());
}

/// The ring fixture: a legal placement of a ring around three groups, with a
/// block outside it, and a compose setup for it.
fn ringed(scratch: &Scratch) -> (Json, Json, Placement, Json) {
    let fixture = repository().join("analog-pcell/tests/fixtures/ring");
    let problem = json_of(&fixture.join("problem.json"));
    let plan = json_of(&fixture.join("plan.json"));
    let placement: Placement = serde_json::from_value(json_of(&fixture.join("pass.json"))).unwrap();
    write_reports(scratch, &problem);
    let setup = json!({
        "schema": "analog-pcell.compose_setup/1",
        "pdk": {"variant": "sky130A"},
        "blocks": problem["blocks"].as_array().unwrap().iter().map(|block| json!({
            "id": block["id"], "generator_report": format!("gen/{}.json", block["id"].as_str().unwrap())
        })).collect::<Vec<_>>(),
        "options": {"cell_name": "top", "output": "top.gds"}
    });
    (problem, plan, placement, setup)
}

#[test]
fn a_ringed_placement_is_refused_before_any_request() {
    let scratch = Scratch::new();
    let (problem, plan, placement, setup) = ringed(&scratch);
    let refused = EmitError::Enclosure {
        rings: vec!["guard".to_owned()],
    };
    let error = run(&scratch, &problem, &plan, &placement, &setup).unwrap_err();
    assert_eq!(error, refused);
    let shown = error.to_string();
    assert!(shown.contains("guard ring(s) guard"), "{shown}");
    assert!(shown.contains("klt.gen_compose.request/1"), "{shown}");
    assert!(shown.contains("options.check_placement"), "{shown}");
    // With routes too: the refusal comes before any route is read, so even
    // an empty routes document, or one that disagrees with the problem, is
    // never reached.
    let empty =
        Routes::from_json(r#"{"schema": "analog-pcell.routes/1", "dbu_nm": 1, "nets": []}"#)
            .unwrap();
    assert_eq!(
        run_routed(&scratch, &problem, &plan, &placement, &setup, Some(&empty)).unwrap_err(),
        refused
    );
    let stray = Routes::from_json(
        r#"{"schema": "analog-pcell.routes/1", "dbu_nm": 1, "nets": [
            {"name": "nowhere", "segments": [{"layer": "m1", "x0": 0, "y0": 0, "x1": 1, "y1": 1}]}
        ]}"#,
    )
    .unwrap();
    assert_eq!(
        run_routed(&scratch, &problem, &plan, &placement, &setup, Some(&stray)).unwrap_err(),
        refused
    );
    // A broken ringed placement is refused with its report, as for any placement.
    let mut moved = serde_json::to_value(&placement).unwrap();
    moved["blocks"][4]["x"] = json!(100);
    moved["blocks"][4]["y"] = json!(120);
    let placement: Placement = serde_json::from_value(moved).unwrap();
    assert!(matches!(
        run(&scratch, &problem, &plan, &placement, &setup),
        Err(EmitError::Violations(_))
    ));

    // The command exits 2, names the ring and writes nothing.
    let ringed_setup = setup;
    std::fs::copy(
        repository().join("analog-pcell/tests/fixtures/ring/plan.json"),
        scratch.path().join("plan.json"),
    )
    .unwrap();
    scratch.write("problem.json", &problem.to_string());
    scratch.write("placement.json", &placement_json(&ringed(&scratch).2));
    scratch.write("compose-setup.json", &ringed_setup.to_string());
    let output = scratch.path().join("build/compose-request.json");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    for routes in [None, Some(&empty)] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_analog-pcell"));
        command
            .current_dir(scratch.path())
            .arg("emit")
            .arg("--problem")
            .arg(scratch.path().join("problem.json"))
            .arg("--placement")
            .arg(scratch.path().join("placement.json"))
            .arg("--setup")
            .arg(scratch.path().join("compose-setup.json"))
            .arg("--output")
            .arg(&output);
        if let Some(routes) = routes {
            scratch.write("routes.json", &serde_json::to_string(routes).unwrap());
            command
                .arg("--routes")
                .arg(scratch.path().join("routes.json"));
        }
        let done = command.output().unwrap();
        assert_eq!(done.status.code(), Some(2), "{done:?}");
        let stderr = String::from_utf8(done.stderr).unwrap();
        assert!(stderr.contains("guard ring(s) guard"), "{stderr}");
        assert!(stderr.contains("klt.gen_compose.request/1"), "{stderr}");
        assert!(done.stdout.is_empty());
        assert!(!output.exists(), "no request was written");
    }
}
