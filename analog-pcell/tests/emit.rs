//! The emitter: the five-transistor case from `place`, and every refusal.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use analog_pcell::{
    emit, place, ComposeRequest, ComposeSetup, Document, EmitError, InputError, Kind, LayoutPlan,
    Mismatch, Options, Orientation, Outcome, PlaceReport, Placement, Problem,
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
        "ports": block["pins"]
            .as_array()
            .unwrap()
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
    let (problem, plan) = typed(problem, plan);
    emit(&problem, &plan, placement, &setup_of(setup), scratch.path())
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
    assert_eq!(request.routing.as_ref().unwrap().width_um, 0.17);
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
