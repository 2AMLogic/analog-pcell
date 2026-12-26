//! The checker against the fixtures in `tests/fixtures`, and input errors.

use std::path::PathBuf;
use std::process::{Command, Output};

use analog_pcell::{
    check, Kind, LayoutPlan, Orientation, Placement, Problem, Quantity, Relation, Report, Value,
    MAX_VIOLATIONS,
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

fn run(case: &str, placement: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
        .arg("check")
        .arg("--problem")
        .arg(fixtures().join(case).join("problem.json"))
        .arg("--placement")
        .arg(fixtures().join(case).join(placement))
        .output()
        .unwrap()
}

fn evaluate(problem: &Json, plan: &Json, placement: &Json) -> Result<Report, String> {
    let show = |e: analog_pcell::InputError| e.to_string();
    let problem = Problem::from_json(&problem.to_string()).map_err(show)?;
    let plan = LayoutPlan::from_json(&plan.to_string()).map_err(show)?;
    let placement = Placement::from_json(&placement.to_string()).map_err(show)?;
    check(&problem, &plan, &placement).map_err(show)
}

/// The symmetry fixture: a passing problem, plan and placement to mutate.
fn symmetric() -> (Json, Json, Json) {
    (
        json_of("symmetry/problem.json"),
        json_of("plan.json"),
        json_of("symmetry/pass.json"),
    )
}

#[test]
#[cfg(unix)]
fn check_accepts_non_utf8_paths() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let directory = std::env::temp_dir().join(format!("analog-pcell-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join(OsStr::from_bytes(b"placement-\xff.json"));
    symlink(fixtures().join("symmetry/pass.json"), &path).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
        .arg("check")
        .arg("--problem")
        .arg(fixtures().join("symmetry/problem.json"))
        .arg("--placement")
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(directory).unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, run("symmetry", "pass.json").stdout);
}

#[test]
fn each_check_has_a_passing_and_a_failing_fixture() {
    for (case, kind) in [
        ("overlap", Kind::Overlap),
        ("spacing", Kind::Spacing),
        ("symmetry", Kind::Symmetry),
        ("proximity", Kind::Proximity),
        ("alignment", Kind::Alignment),
        ("keep_out", Kind::KeepOut),
        ("outline", Kind::Outline),
    ] {
        let pass = run(case, "pass.json");
        assert_eq!(pass.status.code(), Some(0), "{case}: {pass:?}");
        let fail = run(case, "fail.json");
        assert_eq!(fail.status.code(), Some(1), "{case}: {fail:?}");

        let report: Json = serde_json::from_slice(&fail.stdout).unwrap();
        let kinds: Vec<&Json> = report["violations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| &v["kind"])
            .collect();
        let expected = serde_json::to_value(kind).unwrap();
        assert!(!kinds.is_empty(), "{case}");
        assert!(kinds.iter().all(|k| **k == expected), "{case}: {kinds:?}");
    }
}

#[test]
fn one_database_unit_breaks_symmetry_and_names_both_blocks() {
    let (problem, plan, placement) = symmetric();
    for block in [0, 1] {
        for field in ["x", "y"] {
            for step in [-1, 1] {
                let mut moved = placement.clone();
                let value = moved["blocks"][block][field].as_i64().unwrap();
                moved["blocks"][block][field] = json!(value + step);
                let report = evaluate(&problem, &plan, &moved).unwrap();
                assert_eq!(report.violation_count, 1, "{block} {field} {step}");
                let violation = &report.violations[0];
                assert_eq!(violation.kind, Kind::Symmetry);
                assert_eq!(violation.blocks, ["left", "right"]);
                assert_eq!(violation.constraint.as_deref(), Some("diff"));
            }
        }
    }
}

#[test]
fn symmetry_is_exact_on_a_half_unit_axis() {
    let (problem, plan, mut placement) = symmetric();
    // Blocks at 0..100 and 121..221 mirror about x = 110.5.
    placement["blocks"][1]["x"] = json!(221);
    placement["axes"][0]["twice_position"] = json!(221);
    let report = evaluate(&problem, &plan, &placement).unwrap();
    // Only the 80-wide self-symmetric block is now half a unit off.
    assert_eq!(report.violation_count, 1);
    assert_eq!(report.violations[0].quantity, Quantity::TwiceCenter);
    assert_eq!(report.violations[0].measured, Value::Integer(220));
    assert_eq!(report.violations[0].required, Value::Integer(221));
}

#[test]
fn a_pair_needs_mirrored_orientations() {
    let (problem, plan, mut placement) = symmetric();
    // The same bounding box, not mirrored.
    placement["blocks"][1] = json!({"id": "right", "x": 120, "y": 0, "orientation": "none"});
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.violation_count, 1);
    assert_eq!(report.violations[0].quantity, Quantity::Orientation);
    assert_eq!(
        report.violations[0].required,
        Value::Orientation(Orientation::MirrorX)
    );
}

#[test]
fn a_horizontal_axis_mirrors_top_to_bottom() {
    let (mut problem, plan, mut placement) = symmetric();
    problem["symmetry_axes"][0] =
        json!({"id": "diff", "axis": "horizontal", "pairs": [{"a": "left", "b": "right"}]});
    placement["blocks"][1] = json!({"id": "right", "x": 0, "y": 300, "orientation": "mirror_y"});
    // 0..50 and 250..300 mirror about y = 150.
    placement["axes"][0]["twice_position"] = json!(300);
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert!(report.satisfied, "{report:?}");
}

#[test]
fn a_pair_spacing_replaces_the_default() {
    let (mut problem, plan, mut placement) = symmetric();
    problem["min_spacing"] = json!(20);
    placement["blocks"][1]["x"] = json!(200);
    placement["axes"][0]["twice_position"] = json!(200);
    placement["blocks"][2]["x"] = json!(60);
    let abutting = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(abutting.violation_count, 1);
    assert_eq!(abutting.violations[0].kind, Kind::Spacing);
    problem["spacings"] = json!([{"a": "right", "b": "left", "min": 0}]);
    assert!(evaluate(&problem, &plan, &placement).unwrap().satisfied);
}

#[test]
fn an_overlapping_pair_also_breaks_a_positive_spacing() {
    let mut problem = json_of("overlap/problem.json");
    let plan = json_of("plan.json");
    let placement = json_of("overlap/fail.json");
    let overlap = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(overlap.violation_count, 1);
    let pair = overlap.violations[0].blocks.clone();

    let kinds = |problem: &Json| {
        let report = evaluate(problem, &plan, &placement).unwrap();
        assert_eq!(report.violation_count, report.violations.len() as u64);
        let found: Vec<_> = report
            .violations
            .iter()
            .filter(|v| v.blocks == pair)
            .map(|v| (v.kind, v.measured.clone(), v.required.clone()))
            .collect();
        found
    };
    let area = (
        Kind::Overlap,
        overlap.violations[0].measured.clone(),
        Value::Integer(0),
    );
    let gap = (Kind::Spacing, Value::Integer(0), Value::Integer(20));

    problem["spacings"] = json!([{"a": pair[0], "b": pair[1], "min": 20}]);
    assert_eq!(kinds(&problem), [area.clone(), gap.clone()]);
    problem["min_spacing"] = json!(20);
    problem["spacings"] = json!([]);
    assert_eq!(kinds(&problem), [area.clone(), gap]);
    problem["spacings"] = json!([{"a": pair[0], "b": pair[1], "min": 0}]);
    assert_eq!(kinds(&problem), [area]);
}

#[test]
fn a_block_outside_the_outline_reports_the_area_outside() {
    let (mut problem, plan, placement) = symmetric();
    // `right` is mirrored about x = 110, so it covers 120..220: a strip 20
    // wide and 50 tall lies beyond x = 200.
    problem["outline"] = json!({"x0": 0, "y0": 0, "x1": 200, "y1": 140});
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.violation_count, 1);
    let outside = &report.violations[0];
    assert_eq!(outside.kind, Kind::Outline);
    assert_eq!(outside.blocks, ["right"]);
    assert_eq!(outside.constraint, None);
    assert_eq!(
        (
            outside.quantity,
            outside.measured.clone(),
            outside.relation,
            outside.required.clone()
        ),
        (
            Quantity::OutsideArea,
            Value::Integer(1000),
            Relation::Equal,
            Value::Integer(0)
        )
    );
    problem["outline"]["x1"] = json!(220);
    assert!(evaluate(&problem, &plan, &placement).unwrap().satisfied);
}

#[test]
fn records_must_be_objects_and_enums_strings() {
    let (mut problem, mut plan, placement) = symmetric();
    problem["spacings"] = json!([{"a": "left", "b": "right", "min": 0}]);
    problem["proximity_groups"] = json!([{"id": "p", "blocks": ["left", "right"], "max_gap": 500}]);
    problem["alignments"] = json!([{"id": "a", "edge": "bottom", "blocks": ["left", "right"]}]);
    problem["keep_outs"] =
        json!([{"id": "k", "rect": {"x0": 900, "y0": 900, "x1": 910, "y1": 910}}]);
    plan["device_groups"][0]["orientation"] = json!("none");
    let base = [problem, plan, placement];
    assert!(evaluate(&base[0], &base[1], &base[2]).unwrap().satisfied);

    let error_at = |document: usize, pointer: &str, replacement: Json| {
        let mut documents = base.clone();
        *documents[document].pointer_mut(pointer).unwrap() = replacement;
        let [problem, plan, placement] = documents;
        evaluate(&problem, &plan, &placement).unwrap_err()
    };
    // (document, JSON pointer, JSON path)
    let records = [
        (0, "", "."),
        (0, "/blocks/0", "blocks[0]"),
        (0, "/blocks/0/bbox", "blocks[0].bbox"),
        (0, "/blocks/0/pins/0", "blocks[0].pins[0]"),
        (0, "/spacings/0", "spacings[0]"),
        (0, "/symmetry_axes/0", "symmetry_axes[0]"),
        (0, "/symmetry_axes/0/pairs/0", "symmetry_axes[0].pairs[0]"),
        (0, "/proximity_groups/0", "proximity_groups[0]"),
        (0, "/alignments/0", "alignments[0]"),
        (0, "/keep_outs/0", "keep_outs[0]"),
        (0, "/keep_outs/0/rect", "keep_outs[0].rect"),
        (1, "", "."),
        (1, "/device_groups/0", "device_groups[0]"),
        (2, "", "."),
        (2, "/blocks/1", "blocks[1]"),
        (2, "/axes/0", "axes[0]"),
    ];
    for (document, pointer, path) in records {
        let error = error_at(document, pointer, json!(["right", 220, 0, "mirror_x"]));
        assert!(error.contains(&format!(": {path}: ")), "{error}");
        assert!(error.contains("expected an object"), "{error}");
    }
    let enums = [
        (
            0,
            "/symmetry_axes/0/axis",
            "symmetry_axes[0].axis",
            "vertical",
        ),
        (0, "/alignments/0/edge", "alignments[0].edge", "bottom"),
        (
            1,
            "/device_groups/0/orientation",
            "device_groups[0].orientation",
            "none",
        ),
        (
            2,
            "/blocks/1/orientation",
            "blocks[1].orientation",
            "mirror_x",
        ),
    ];
    for (document, pointer, path, name) in enums {
        let error = error_at(document, pointer, json!({ name: null }));
        assert!(error.contains(&format!(": {path}: ")), "{error}");
        assert!(error.contains("expected a string"), "{error}");
    }
    // Duplicate keys are still caught.
    let text = base[2].to_string().replacen("{", "{\"dbu_nm\":1,", 1);
    let error = Placement::from_json(&text).unwrap_err();
    assert!(error.message.contains("duplicate field"), "{error}");
}

#[test]
fn any_declared_plan_orientation_is_unchecked() {
    let (problem, mut plan, placement) = symmetric();
    assert!(evaluate(&problem, &plan, &placement)
        .unwrap()
        .unchecked
        .is_empty());
    for orientation in ["none", "mirror_y"] {
        plan["device_groups"][1]["orientation"] = json!(orientation);
        let report = evaluate(&problem, &plan, &placement).unwrap();
        assert!(report.satisfied);
        assert_eq!(report.unchecked, ["layout_plan.device_groups.orientation"]);
    }
}

#[test]
fn unknown_fields_name_the_json_path() {
    let (problem, plan, placement) = symmetric();
    let cases: [(usize, &str, &str); 7] = [
        (0, "", "colour"),
        (0, "/blocks/1", "blocks[1].colour"),
        (0, "/blocks/0/bbox", "blocks[0].bbox.colour"),
        (0, "/blocks/0/pins/0", "blocks[0].pins[0].colour"),
        (
            0,
            "/symmetry_axes/0/pairs/0",
            "symmetry_axes[0].pairs[0].colour",
        ),
        (2, "", "colour"),
        (2, "/blocks/2", "blocks[2].colour"),
    ];
    for (document, pointer, path) in cases {
        let mut documents = [problem.clone(), plan.clone(), placement.clone()];
        documents[document].pointer_mut(pointer).unwrap()["colour"] = json!(1);
        let [problem, plan, placement] = documents;
        let error = evaluate(&problem, &plan, &placement).unwrap_err();
        assert!(error.contains(&format!(": {path}: ")), "{error}");
        assert!(error.contains("unknown field `colour`"), "{error}");
    }
}

#[test]
fn unknown_layout_plan_fields_are_tolerated() {
    let (problem, mut plan, placement) = symmetric();
    plan["added_later"] = json!(true);
    plan["device_groups"][0]["added_later"] = json!(true);
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert!(report.satisfied);
    assert!(report.unchecked.is_empty());
    plan["rows"] = json!([{"order": ["left"]}]);
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.unchecked, ["layout_plan.rows"]);
}

#[test]
fn inconsistent_documents_are_errors_that_name_the_path() {
    let base = symmetric();
    // (document, JSON pointer, replacement, expected error prefix)
    let cases = [
        (
            0,
            "/blocks/0/id",
            json!("nope"),
            "problem: blocks[0].id: unknown layout-plan",
        ),
        (
            0,
            "/blocks/0/bbox/x1",
            json!(0),
            "problem: blocks[0].bbox: needs",
        ),
        (
            0,
            "/blocks/0/bbox/x1",
            json!(1_i64 << 40),
            "problem: blocks[0].bbox.x1: ",
        ),
        (
            0,
            "/symmetry_axes/0/pairs/0/b",
            json!("nope"),
            "problem: symmetry_axes[0].pairs[0].b: unknown block \"nope\"",
        ),
        (
            0,
            "/symmetry_axes/0/self_symmetric/0",
            json!("left"),
            "problem: symmetry_axes[0].self_symmetric[0]: duplicate",
        ),
        (
            1,
            "/device_groups/1/id",
            json!("left"),
            "layout plan: device_groups[1].id: duplicate",
        ),
        (
            2,
            "/blocks/1/id",
            json!("nope"),
            "placement: blocks[1].id: unknown block",
        ),
        (
            2,
            "/blocks/1/id",
            json!("left"),
            "placement: blocks[1].id: duplicate",
        ),
        (
            2,
            "/axes/0/id",
            json!("nope"),
            "placement: axes[0].id: unknown symmetry axis",
        ),
        (2, "/dbu_nm", json!(5), "placement: dbu_nm: "),
        (
            2,
            "/blocks/0/x",
            json!(1.5),
            "placement: blocks[0].x: invalid type",
        ),
    ];
    for (document, pointer, replacement, expected) in cases {
        let mut documents = [base.0.clone(), base.1.clone(), base.2.clone()];
        *documents[document].pointer_mut(pointer).unwrap() = replacement;
        let [problem, plan, placement] = documents;
        let error = evaluate(&problem, &plan, &placement).unwrap_err();
        assert!(error.starts_with(expected), "{error}");
    }
}

#[test]
fn a_net_name_is_required_even_without_routing() {
    let (mut problem, plan, placement) = symmetric();
    problem["nets"] = json!([{"name": "", "pins": [{"block": "left", "pin": "G"}, {"block": "right", "pin": "G"}]}]);
    assert_eq!(
        evaluate(&problem, &plan, &placement).unwrap_err(),
        "problem: nets[0].name: must not be empty"
    );
}

#[test]
fn constraint_lists_report_dangling_blocks() {
    for (case, list) in [
        ("proximity", "proximity_groups"),
        ("alignment", "alignments"),
    ] {
        let mut problem = json_of(&format!("{case}/problem.json"));
        problem[list][0]["blocks"][1] = json!("nope");
        let placement = json_of(&format!("{case}/pass.json"));
        let error = evaluate(&problem, &json_of("plan.json"), &placement).unwrap_err();
        let expected = format!("problem: {list}[0].blocks[1]: unknown block");
        assert!(error.starts_with(&expected), "{error}");
    }
}

#[test]
fn missing_blocks_and_enclosures_are_rejected() {
    let (problem, plan, placement) = symmetric();
    let mut short = placement.clone();
    short["blocks"].as_array_mut().unwrap().pop();
    let error = evaluate(&problem, &plan, &short).unwrap_err();
    assert!(error.contains("\"tail\" is not placed"), "{error}");

    let mut ringed = plan.clone();
    ringed["device_groups"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "ring", "encloses": ["left"]}));
    let error = evaluate(&problem, &ringed, &placement).unwrap_err();
    assert!(
        error.starts_with("layout plan: device_groups[3].encloses: "),
        "{error}"
    );

    let mut extra = plan.clone();
    extra["device_groups"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "cap"}));
    let error = evaluate(&problem, &extra, &placement).unwrap_err();
    assert!(
        error.contains("no block for layout-plan device group \"cap\""),
        "{error}"
    );
}

#[test]
fn the_violation_list_is_bounded_and_counts_everything() {
    let ids: Vec<String> = (0..20).map(|i| format!("b{i}")).collect();
    let plan = json!({"device_groups": ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()});
    let bbox = json!({"x0": 0, "y0": 0, "x1": 10, "y1": 10});
    let problem = json!({
        "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
        "blocks": ids.iter().map(|id| json!({"id": id, "bbox": bbox})).collect::<Vec<_>>(),
    });
    let placement = json!({
        "schema": "analog-pcell.placement/1", "dbu_nm": 1,
        "blocks": ids.iter().map(|id| json!({"id": id, "x": 0, "y": 0})).collect::<Vec<_>>(),
    });
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.violation_count, 190);
    assert_eq!(report.violations.len(), MAX_VIOLATIONS);
    assert_eq!(report.max_violations, MAX_VIOLATIONS);
    assert!(!report.satisfied);
    assert_eq!(report.violations[0].blocks, ["b0", "b1"]);
}

#[test]
fn output_bytes_are_pinned_and_repeatable() {
    let first = run("symmetry", "fail.json");
    let second = run("symmetry", "fail.json");
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(
        String::from_utf8(first.stdout).unwrap(),
        read("symmetry/fail.report.json")
    );
}

#[test]
fn unreadable_input_and_bad_usage_exit_2() {
    let missing = run("symmetry", "absent.json");
    assert_eq!(missing.status.code(), Some(2));
    assert!(missing.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("cannot read"));

    let usage = Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
        .arg("check")
        .output()
        .unwrap();
    assert_eq!(usage.status.code(), Some(2));
}

/// A pair of two shapes of one size, and a centred block of two widths: a
/// passing problem, plan and placement to mutate.
fn variant_case() -> (Json, Json, Json) {
    let shapes = json!([
        {"variant_id": "x", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 8}},
        {"variant_id": "y", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 8}}
    ]);
    (
        json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": [
                {"id": "a", "variants": shapes},
                {"id": "b", "variants": shapes},
                {"id": "s", "variants": [
                    {"variant_id": "wide", "bbox": {"x0": 0, "y0": 0, "x1": 8, "y1": 10}},
                    {"variant_id": "narrow", "bbox": {"x0": 0, "y0": 0, "x1": 6, "y1": 10}}
                ]}
            ],
            "symmetry_axes": [{"id": "diff", "axis": "vertical",
                               "pairs": [{"a": "a", "b": "b"}], "self_symmetric": ["s"]}],
        }),
        json!({"device_groups": [{"id": "a"}, {"id": "b"}, {"id": "s"}]}),
        json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [{"id": "a", "x": 0, "y": 0, "variant_id": "x"},
                       {"id": "b", "x": 20, "y": 0, "orientation": "mirror_x", "variant_id": "x"},
                       {"id": "s", "x": 6, "y": 20, "variant_id": "wide"}],
            "axes": [{"id": "diff", "twice_position": 20}],
        }),
    )
}

#[test]
fn a_pair_selects_one_variant_twice_and_is_still_held_to_the_mirror() {
    let (problem, plan, mut placement) = variant_case();
    assert!(evaluate(&problem, &plan, &placement).unwrap().satisfied);

    // The two shapes have the same size: only the ids differ.
    placement["blocks"][1]["variant_id"] = json!("y");
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.violation_count, 1);
    assert_eq!(
        serde_json::to_value(&report.violations[0]).unwrap(),
        json!({
            "kind": "symmetry", "constraint": "diff", "blocks": ["a", "b"],
            "quantity": "variant", "measured": "y", "relation": "equal", "required": "x"
        })
    );
    placement["blocks"][0]["variant_id"] = json!("y");
    placement["blocks"][1]["variant_id"] = json!("x");
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.violations[0].measured, Value::Variant("x".into()));
    assert_eq!(report.violations[0].required, Value::Variant("y".into()));

    // One id is not enough: the mirror checks still hold, after the id.
    placement["blocks"][1]["x"] = json!(21);
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.violation_count, 2);
    assert_eq!(report.violations[0].quantity, Quantity::Variant);
    assert_eq!(report.violations[1].quantity, Quantity::TwiceCenterSum);
    placement["blocks"][0]["variant_id"] = json!("x");
    placement["blocks"][1]["variant_id"] = json!("x");
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.violation_count, 1);
    assert_eq!(report.violations[0].quantity, Quantity::TwiceCenterSum);

    // The same box, not mirrored.
    placement["blocks"][1]["x"] = json!(10);
    placement["blocks"][1]["orientation"] = json!("none");
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.violation_count, 1);
    assert_eq!(report.violations[0].quantity, Quantity::Orientation);

    // A centred block is judged by the shape it selects.
    placement["blocks"][1]["x"] = json!(20);
    placement["blocks"][1]["orientation"] = json!("mirror_x");
    placement["blocks"][2]["variant_id"] = json!("narrow");
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert_eq!(report.violation_count, 1);
    assert_eq!(report.violations[0].quantity, Quantity::TwiceCenter);
    assert_eq!(report.violations[0].measured, Value::Integer(18));
    assert_eq!(report.violations[0].required, Value::Integer(20));
    placement["blocks"][2]["x"] = json!(7);
    assert!(evaluate(&problem, &plan, &placement).unwrap().satisfied);

    // And so is overlap. With the pair spread to the axis position, the
    // narrow shape clears it by a unit; the wide one does not.
    placement["blocks"][0]["x"] = json!(-3);
    placement["blocks"][1]["x"] = json!(23);
    placement["blocks"][2]["x"] = json!(7);
    placement["blocks"][2]["y"] = json!(0);
    assert!(evaluate(&problem, &plan, &placement).unwrap().satisfied);
    placement["blocks"][2]["x"] = json!(6);
    placement["blocks"][2]["variant_id"] = json!("wide");
    let report = evaluate(&problem, &plan, &placement).unwrap();
    assert!(
        report
            .violations
            .iter()
            .any(|v| v.kind == Kind::Overlap && v.blocks == ["a", "s"]),
        "{report:?}"
    );
}
