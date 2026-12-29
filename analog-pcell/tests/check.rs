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
fn missing_blocks_are_rejected() {
    let (problem, plan, placement) = symmetric();
    let mut short = placement.clone();
    short["blocks"].as_array_mut().unwrap().pop();
    let error = evaluate(&problem, &plan, &short).unwrap_err();
    assert!(error.contains("\"tail\" is not placed"), "{error}");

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

/// The ring fixture: a mirrored pair and a tail inside a guard ring, with
/// a capacitor outside it. The ring is 300 × 200 with walls of 10 and a
/// clearance of 5, placed at `x = 65`: its outer rectangle is 65..365 ×
/// 0..200, its cavity 75..355 × 10..190 and the rectangle its members must
/// lie inside 80..350 × 15..185.
fn ringed() -> (Json, Json, Json) {
    (
        json_of("ring/problem.json"),
        json_of("ring/plan.json"),
        json_of("ring/pass.json"),
    )
}

fn judge(problem: &Json, plan: &Json, placement: &Json) -> Report {
    evaluate(problem, plan, placement).unwrap()
}

fn entry<'a>(
    report: &'a Report,
    kind: Kind,
    blocks: &[&str],
) -> Option<&'a analog_pcell::Violation> {
    report.violations.iter().find(|v| {
        v.kind == kind
            && v.blocks
                .iter()
                .map(String::as_str)
                .eq(blocks.iter().copied())
    })
}

/// The enclosure violation of `block` in `report`.
fn enclosed<'a>(report: &'a Report, block: &str) -> Option<&'a analog_pcell::Violation> {
    entry(report, Kind::Enclosure, &[block])
}

#[test]
fn the_ring_fixture_passes_and_fails_by_enclosure() {
    for (placement, code, satisfied) in [("pass.json", 0, true), ("fail.json", 1, false)] {
        let output = run("ring", placement);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        let report: Json = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["satisfied"], satisfied, "{placement}");
    }
    let (problem, plan, _) = ringed();
    let report = judge(&problem, &plan, &json_of("ring/fail.json"));
    // `tail` one unit too near the left wall: a strip 1 × 40 is outside.
    let tail = enclosed(&report, "tail").unwrap();
    assert_eq!(tail.constraint.as_deref(), Some("guard"));
    assert_eq!(
        (
            tail.quantity,
            tail.measured.clone(),
            tail.relation,
            tail.required.clone()
        ),
        (
            Quantity::OutsideArea,
            Value::Integer(40),
            Relation::Equal,
            Value::Integer(0)
        )
    );
    // The capacitor wholly inside the cavity shares all of its area with the
    // ring's outer rectangle, and so is an overlap and a spacing defect too.
    let cap = enclosed(&report, "cap").unwrap();
    assert_eq!(
        (cap.quantity, cap.measured.clone()),
        (Quantity::OverlapArea, Value::Integer(3600))
    );
    let kinds: Vec<Kind> = report.violations.iter().map(|v| v.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::Overlap,
            Kind::Spacing,
            Kind::Enclosure,
            Kind::Enclosure
        ]
    );
    assert_eq!(report.violation_count, 4);
    // The plan's enclosure intent is all checked: nothing is left `unchecked`.
    assert!(report.unchecked.is_empty());
}

#[test]
fn a_ring_and_its_members_are_not_an_overlap_pair() {
    let (problem, plan, mut placement) = ringed();
    // A member wholly inside the outer rectangle breaks neither overlap nor
    // the spacing of 5 between blocks, which the ring's clearance replaces.
    let report = judge(&problem, &plan, &placement);
    assert!(report.satisfied, "{report:?}");
    // Across a wall, the member is judged by the frame alone: no overlap and
    // no spacing defect names the ring.
    placement["blocks"][3]["x"] = json!(70);
    placement["blocks"][3]["y"] = json!(145);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(report.violation_count, 1, "{report:?}");
    assert_eq!(
        enclosed(&report, "tail").unwrap().measured,
        Value::Integer(400)
    );
}

#[test]
fn a_member_is_judged_by_the_inner_rectangle_to_the_unit() {
    let (mut problem, plan, mut placement) = ringed();
    // No axis: the pair sits in the middle band, out of `tail`'s way.
    problem["symmetry_axes"] = json!([]);
    placement["axes"] = json!([]);
    placement["blocks"][1]["x"] = json!(80);
    placement["blocks"][1]["y"] = json!(80);
    placement["blocks"][1]["orientation"] = json!("none");
    placement["blocks"][2]["x"] = json!(230);
    placement["blocks"][2]["y"] = json!(80);
    placement["blocks"][2]["orientation"] = json!("none");
    // `tail` is 80 × 40; the inner rectangle is 80..350 × 15..185. Touching
    // its edges from inside, in a corner or along them, is exactly the clearance.
    for (x, y) in [(80, 15), (270, 15), (80, 145), (270, 145), (190, 15)] {
        placement["blocks"][3]["x"] = json!(x);
        placement["blocks"][3]["y"] = json!(y);
        assert!(judge(&problem, &plan, &placement).satisfied, "{x} {y}");
    }
    // One unit past any edge is a strip outside, and nothing else.
    for (field, edge, step, strip) in [
        ("x", 80, -1, 40),
        ("x", 270, 1, 40),
        ("y", 15, -1, 80),
        ("y", 145, 1, 80),
    ] {
        placement["blocks"][3]["x"] = json!(80);
        placement["blocks"][3]["y"] = json!(15);
        placement["blocks"][3][field] = json!(edge);
        assert!(
            judge(&problem, &plan, &placement).satisfied,
            "{field} {edge}"
        );
        placement["blocks"][3][field] = json!(edge + step);
        let report = judge(&problem, &plan, &placement);
        let tail =
            enclosed(&report, "tail").unwrap_or_else(|| panic!("{field} {edge}: {report:?}"));
        assert_eq!(
            (
                tail.quantity,
                tail.measured.clone(),
                tail.relation,
                tail.required.clone()
            ),
            (
                Quantity::OutsideArea,
                Value::Integer(strip),
                Relation::Equal,
                Value::Integer(0)
            )
        );
        assert_eq!(report.violation_count, 1, "{field} {edge}: {report:?}");
    }
    // Across a wall, and outside the ring altogether, the same measure holds.
    placement["blocks"][3]["x"] = json!(70);
    placement["blocks"][3]["y"] = json!(145);
    // 70..150 against 80..350: a strip 10 × 40 lies outside.
    let report = judge(&problem, &plan, &placement);
    assert_eq!(
        enclosed(&report, "tail").unwrap().measured,
        Value::Integer(400)
    );
    assert_eq!(report.violation_count, 1);
    placement["blocks"][3]["x"] = json!(500);
    placement["blocks"][3]["y"] = json!(500);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(
        enclosed(&report, "tail").unwrap().measured,
        Value::Integer(3200)
    );
    assert_eq!(report.violation_count, 1, "{report:?}");
}

#[test]
fn a_foreign_block_may_neither_touch_a_ring_nor_enter_it() {
    let (mut problem, plan, mut placement) = ringed();
    // Edge and corner contact both reach the ring, with no minimum spacing.
    problem["min_spacing"] = json!(0);
    for (x, y) in [(5, 200), (365, 0), (5, 70), (200, -60), (365, 200)] {
        placement["blocks"][4]["x"] = json!(x);
        placement["blocks"][4]["y"] = json!(y);
        let report = judge(&problem, &plan, &placement);
        assert_eq!(report.violation_count, 1, "{x} {y}: {report:?}");
        let found = enclosed(&report, "cap").unwrap();
        assert_eq!(
            (
                found.quantity,
                found.measured.clone(),
                found.relation,
                found.required.clone()
            ),
            (
                Quantity::Gap,
                Value::Integer(0),
                Relation::AtLeast,
                Value::Integer(1)
            )
        );
    }
    // One unit away passes.
    placement["blocks"][4]["x"] = json!(4);
    placement["blocks"][4]["y"] = json!(200);
    assert!(judge(&problem, &plan, &placement).satisfied);
    // With a minimum spacing, the same contact is a spacing defect as well.
    problem["min_spacing"] = json!(5);
    placement["blocks"][4]["x"] = json!(5);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(report.violation_count, 2, "{report:?}");
    let kinds: Vec<Kind> = report.violations.iter().map(|v| v.kind).collect();
    assert!(
        kinds.contains(&Kind::Spacing) && kinds.contains(&Kind::Enclosure),
        "{report:?}"
    );
    // One unit into the frame is an intrusion of that strip.
    placement["blocks"][4]["x"] = json!(64);
    placement["blocks"][4]["y"] = json!(0);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(
        enclosed(&report, "cap").unwrap().measured,
        Value::Integer(59 * 60)
    );
    // Wholly inside the cavity is an intrusion of the whole block, and the
    // members are not named for it.
    placement["blocks"][4]["x"] = json!(200);
    placement["blocks"][4]["y"] = json!(120);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(
        enclosed(&report, "cap").unwrap().measured,
        Value::Integer(3600)
    );
    assert!(
        report
            .violations
            .iter()
            .all(|v| v.blocks == ["cap"] || v.blocks == ["guard", "cap"]),
        "{report:?}"
    );
}

#[test]
fn members_keep_their_constraints_on_one_another() {
    let (problem, plan, mut placement) = ringed();
    // `tail` one unit too near `left`: the spacing of 5 still applies between members.
    placement["blocks"][3]["y"] = json!(69);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(report.violation_count, 1, "{report:?}");
    assert_eq!(report.violations[0].kind, Kind::Spacing);
    assert_eq!(report.violations[0].blocks, ["left", "tail"]);
    // Overlapping members are an overlap, the pair is still held to its
    // mirror, and a ring moved off its members is an enclosure defect.
    placement["blocks"][3]["y"] = json!(40);
    placement["blocks"][2]["x"] = json!(286);
    placement["blocks"][0]["x"] = json!(100);
    let report = judge(&problem, &plan, &placement);
    for kind in [
        Kind::Overlap,
        Kind::Spacing,
        Kind::Symmetry,
        Kind::Enclosure,
    ] {
        assert!(
            report.violations.iter().any(|v| v.kind == kind),
            "{kind:?}: {report:?}"
        );
    }
    assert!(enclosed(&report, "left").is_some() && enclosed(&report, "tail").is_some());
    assert!(enclosed(&report, "right").is_none(), "{report:?}");
}

#[test]
fn a_translated_or_mirrored_ring_keeps_its_frame() {
    let (mut problem, plan, mut placement) = ringed();
    // A ring drawn off the origin, placed so that its outer rectangle is
    // 65..365 × 0..200 as before, is the same frame.
    problem["blocks"][0]["bbox"] = json!({"x0": 10, "y0": 20, "x1": 310, "y1": 220});
    placement["blocks"][0]["x"] = json!(55);
    placement["blocks"][0]["y"] = json!(-20);
    assert!(judge(&problem, &plan, &placement).satisfied);
    // So is that ring under every orientation: the walls are a centred inset,
    // so the cavity and the members' rectangle follow the oriented box.
    for (orientation, x, y) in [
        ("mirror_x", 375, -20),
        ("mirror_y", 55, 220),
        ("rotate_180", 375, 220),
    ] {
        placement["blocks"][0]["orientation"] = json!(orientation);
        placement["blocks"][0]["x"] = json!(x);
        placement["blocks"][0]["y"] = json!(y);
        let report = judge(&problem, &plan, &placement);
        assert!(report.satisfied, "{orientation}: {report:?}");
        // The same orientation with the frame one unit off leaves the members outside.
        placement["blocks"][0]["x"] = json!(x + 1);
        let report = judge(&problem, &plan, &placement);
        assert!(
            enclosed(&report, "tail").is_some(),
            "{orientation}: {report:?}"
        );
    }
    // The openings follow the ring the same way, and no check reads them: a
    // frame with an opening on each side judges its members alike.
    problem["blocks"][0]["ring"]["openings"] = json!([
        {"side": "left", "start": 80, "end": 120},
        {"side": "right", "start": 80, "end": 120},
        {"side": "bottom", "start": 140, "end": 160}
    ]);
    placement["blocks"][0]["orientation"] = json!("mirror_x");
    placement["blocks"][0]["x"] = json!(375);
    placement["blocks"][0]["y"] = json!(-20);
    assert!(judge(&problem, &plan, &placement).satisfied);
}

#[test]
fn an_opening_reserves_access_and_nothing_else() {
    let (problem, plan, mut placement) = ringed();
    // A member in front of the opening on the left wall (y 80..120) is held
    // to the clearance like any other.
    placement["blocks"][3]["x"] = json!(79);
    placement["blocks"][3]["y"] = json!(75);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(
        enclosed(&report, "tail").unwrap().measured,
        Value::Integer(40)
    );
    // A foreign block in the opening enters the frame all the same.
    placement["blocks"][3]["x"] = json!(80);
    placement["blocks"][4]["x"] = json!(10);
    placement["blocks"][4]["y"] = json!(80);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(
        enclosed(&report, "cap").unwrap().measured,
        Value::Integer(5 * 60)
    );
}

#[test]
fn the_symmetry_axis_of_a_ring_lies_inside_its_cavity() {
    let (mut problem, plan, mut placement) = ringed();
    // The pair mirrors about x = 182.5. The cavity is 75..355 across a
    // vertical axis, so 150 <= twice_position <= 710 is left alone.
    for twice in [150, 365, 710] {
        placement["axes"][0]["twice_position"] = json!(twice);
        let report = judge(&problem, &plan, &placement);
        assert!(
            entry(&report, Kind::Enclosure, &["left", "right"]).is_none(),
            "{twice}"
        );
    }
    for (twice, relation, bound) in [(148, Relation::AtLeast, 150), (712, Relation::AtMost, 710)] {
        placement["axes"][0]["twice_position"] = json!(twice);
        let report = judge(&problem, &plan, &placement);
        let axis = entry(&report, Kind::Enclosure, &["left", "right"]).unwrap();
        assert_eq!(axis.constraint.as_deref(), Some("guard"));
        assert_eq!(
            (
                axis.quantity,
                axis.measured.clone(),
                axis.relation,
                axis.required.clone()
            ),
            (
                Quantity::TwiceAxisPosition,
                Value::Integer(twice),
                relation,
                Value::Integer(bound)
            )
        );
    }
    // Top to bottom: 15..65 mirrors 120..170 about y = 92.5, inside the cavity 10..190.
    problem["symmetry_axes"][0]["axis"] = json!("horizontal");
    placement["blocks"][1]["x"] = json!(90);
    placement["blocks"][1]["y"] = json!(15);
    placement["blocks"][2]["x"] = json!(90);
    placement["blocks"][2]["y"] = json!(170);
    placement["blocks"][2]["orientation"] = json!("mirror_y");
    placement["axes"][0]["twice_position"] = json!(185);
    assert!(judge(&problem, &plan, &placement).satisfied);
    // 170..220 mirrors 250..300 about y = 235, above the cavity.
    placement["blocks"][1]["y"] = json!(170);
    placement["blocks"][2]["y"] = json!(300);
    placement["axes"][0]["twice_position"] = json!(470);
    let report = judge(&problem, &plan, &placement);
    let axis = entry(&report, Kind::Enclosure, &["left", "right"]).unwrap();
    assert_eq!(
        (axis.measured.clone(), axis.relation, axis.required.clone()),
        (Value::Integer(470), Relation::AtMost, Value::Integer(380))
    );
    assert!(
        entry(&report, Kind::Symmetry, &["left", "right"]).is_none(),
        "{report:?}"
    );
}

#[test]
fn a_ring_is_judged_by_its_walls_against_keep_outs_and_the_outline() {
    let (mut problem, plan, placement) = ringed();
    // Inside the cavity a keep-out touches no wall, so the ring is clear of it.
    problem["keep_outs"] =
        json!([{"id": "k", "rect": {"x0": 200, "y0": 120, "x1": 260, "y1": 180}}]);
    assert!(judge(&problem, &plan, &placement).satisfied);
    // Across the left wall (65..75), from outside or from the cavity, only the wall counts.
    for (x0, x1, shared) in [(60, 75, 200), (70, 90, 100), (60, 90, 200)] {
        problem["keep_outs"][0]["rect"] = json!({"x0": x0, "y0": 120, "x1": x1, "y1": 140});
        let report = judge(&problem, &plan, &placement);
        assert_eq!(report.violation_count, 1, "{x0}: {report:?}");
        let violation = &report.violations[0];
        assert_eq!(
            (
                violation.kind,
                violation.constraint.clone(),
                violation.blocks.clone(),
                violation.quantity,
                violation.measured.clone()
            ),
            (
                Kind::KeepOut,
                Some("k".to_owned()),
                vec!["guard".to_owned()],
                Quantity::OverlapArea,
                Value::Integer(shared)
            )
        );
    }
    problem["keep_outs"] = json!([]);
    // The outer rectangle is what must lie inside the outline.
    problem["outline"] = json!({"x0": 0, "y0": 0, "x1": 365, "y1": 200});
    assert!(judge(&problem, &plan, &placement).satisfied);
    problem["outline"]["y1"] = json!(199);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(report.violation_count, 1, "{report:?}");
    assert_eq!(
        (
            report.violations[0].kind,
            report.violations[0].blocks.clone(),
            report.violations[0].measured.clone()
        ),
        (Kind::Outline, vec!["guard".to_owned()], Value::Integer(300))
    );
}

#[test]
fn enclosure_violations_obey_the_report_cap() {
    let (mut problem, mut plan, mut placement) = ringed();
    // Every one of 102 extra members is outside the ring: 100 are listed, all
    // are counted, in the plan's `encloses` order.
    let mut members = vec![json!("left"), json!("right"), json!("tail")];
    for i in 0..102 {
        let id = format!("m{i}");
        plan["device_groups"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": id}));
        problem["blocks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": id, "bbox": {"x0": 0, "y0": 0, "x1": 1, "y1": 1}}));
        placement["blocks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": id, "x": 1000 + 10 * i, "y": 1000}));
        members.push(json!(id));
    }
    plan["device_groups"][0]["encloses"] = json!(members);
    let report = judge(&problem, &plan, &placement);
    assert_eq!(report.violation_count, 102);
    assert_eq!(report.violations.len(), MAX_VIOLATIONS);
    assert_eq!(report.violations[0].blocks, ["m0"]);
    assert_eq!(report.violations[99].blocks, ["m99"]);
    assert!(report
        .violations
        .iter()
        .all(|v| v.kind == Kind::Enclosure && v.constraint.as_deref() == Some("guard")));
}

#[test]
fn ring_documents_report_their_errors_by_path() {
    let documents = ringed();
    let base = [documents.0, documents.1, documents.2];
    assert!(evaluate(&base[0], &base[1], &base[2]).is_ok());

    let error_without = |document: usize, pointer: &str, key: &str| {
        let mut documents = base.clone();
        documents[document]
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
        let [problem, plan, placement] = documents;
        evaluate(&problem, &plan, &placement).unwrap_err()
    };
    let ring = json!({"wall": 10, "clearance": 5});
    let openings = |n: usize| -> Json {
        (0..n)
            .map(|i| json!({"side": "top", "start": 10 + 4 * i, "end": 12 + 4 * i}))
            .collect()
    };
    let cases = [
        // (document, JSON pointer, replacement, error prefix; empty when the documents accept it)
        (0, "/blocks/0/ring/wall", json!(0), "problem: blocks[0].ring.wall: 0 is outside 1..=1073741824"),
        (0, "/blocks/0/ring/wall", json!(-1), "problem: blocks[0].ring.wall: -1 is outside 1..=1073741824"),
        (0, "/blocks/0/ring/wall", json!(150), "problem: blocks[0].ring.wall: leaves no cavity inside a 300 × 200 bbox"),
        (0, "/blocks/0/ring/clearance", json!(-1), "problem: blocks[0].ring.clearance: -1 is outside 0..=1073741824"),
        (0, "/blocks/0/ring/clearance", json!(140), "problem: blocks[0].ring.clearance: leaves no room for a member inside the 280 × 180 cavity with a wall of 10"),
        (0, "/blocks/0/ring/clearance", json!(1 << 30), "problem: blocks[0].ring.clearance: leaves no room for a member"),
        (0, "/blocks/0/ring/clearance", json!(0), ""),
        (0, "/blocks/0/ring/openings/0/end", json!(80), "problem: blocks[0].ring.openings[0].end: needs to be greater than start"),
        (0, "/blocks/0/ring/openings/0/start", json!(0), "problem: blocks[0].ring.openings[0].start: the opening on the left wall must face the cavity, 10 <= start and end <= 190, so the corners stay solid"),
        (0, "/blocks/0/ring/openings/0/end", json!(200), "problem: blocks[0].ring.openings[0].start: the opening on the left wall must face the cavity, 10 <= start and end <= 190"),
        (0, "/blocks/0/ring/openings/1", json!({"side": "left", "start": 100, "end": 140}), "problem: blocks[0].ring.openings[1].start: overlaps openings[0] on the left wall"),
        (0, "/blocks/0/ring/openings/0/start", json!((1 << 30) + 1), "problem: blocks[0].ring.openings[0].start: 1073741825 is outside -1073741824..=1073741824"),
        (0, "/blocks/0/ring/openings", openings(33), "problem: blocks[0].ring.openings: at most 32 openings"),
        (0, "/blocks/0/ring/openings", openings(32), ""),
        (0, "/blocks/0/ring/openings/0/side", json!({"left": 1}), "problem: blocks[0].ring.openings[0].side: invalid type: map, expected a string"),
        (0, "/blocks/0/ring/openings/0", json!([1]), "problem: blocks[0].ring.openings[0]: invalid type: sequence, expected an object"),
        (0, "/blocks/0/ring", json!(10), "problem: blocks[0].ring: invalid type: integer `10`, expected an object"),
        (0, "/blocks/0/ring/depth", json!(1), "problem: blocks[0].ring"),
        (
            0,
            "/blocks/0",
            json!({"id": "guard", "ring": ring, "variants": [
                {"variant_id": "a", "bbox": {"x0": 0, "y0": 0, "x1": 300, "y1": 200}}]}),
            "problem: blocks[0].ring: a ring is rigid: it has bbox and no variants"
        ),
        (0, "/blocks/0/bbox/x1", json!((1 << 30) + 1), "problem: blocks[0].bbox.x1: 1073741825 is outside -1073741824..=1073741824"),
        (0, "/spacings", json!([{"a": "guard", "b": "left", "min": 3}]), "problem: spacings[0]: \"guard\" encloses \"left\"; the ring's clearance governs their gap, not a pair spacing"),
        (0, "/spacings", json!([{"a": "left", "b": "guard", "min": 3}]), "problem: spacings[0]: \"guard\" encloses \"left\""),
        (0, "/spacings", json!([{"a": "left", "b": "tail", "min": 3}]), ""),
        (0, "/symmetry_axes/0/self_symmetric", json!(["guard"]), "problem: symmetry_axes[0].self_symmetric[0]: ring \"guard\" cannot be mirrored or centred on a symmetry axis"),
        (0, "/symmetry_axes/0/pairs/0/b", json!("cap"), "problem: symmetry_axes[0].pairs[0].b: \"cap\" lies outside every ring but \"left\", on the same axis, is enclosed by ring \"guard\"; a symmetry axis lies wholly inside one ring or wholly outside every ring"),
        (0, "/symmetry_axes/0/self_symmetric", json!(["cap"]), "problem: symmetry_axes[0].self_symmetric[0]: \"cap\" lies outside every ring but \"left\""),
        (1, "/device_groups/0/encloses/0", json!("nope"), "layout plan: device_groups[0].encloses[0]: unknown device group \"nope\""),
        (1, "/device_groups/0/encloses/1", json!("left"), "layout plan: device_groups[0].encloses[1]: duplicate \"left\""),
        (1, "/device_groups/0/encloses/0", json!("guard"), "layout plan: device_groups[0].encloses[0]: \"guard\" encloses itself"),
        (1, "/device_groups/0/encloses", json!([]), "problem: blocks[0].ring: the layout plan's group encloses nothing; a ring needs a nonempty encloses"),
    ];
    for (document, pointer, replacement, expected) in cases {
        let mut documents = base.clone();
        // A field the document lacks yet is added to its parent.
        if documents[document].pointer_mut(pointer).is_some() {
            *documents[document].pointer_mut(pointer).unwrap() = replacement;
        } else {
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            documents[document]
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert(key.to_owned(), replacement);
        }
        let [problem, plan, placement] = documents;
        let result = evaluate(&problem, &plan, &placement);
        if expected.is_empty() {
            assert!(result.unwrap().satisfied, "{pointer}");
        } else {
            let error = result.unwrap_err();
            assert!(error.starts_with(expected), "{pointer}: {error}");
        }
    }
    assert_eq!(
        error_without(0, "/blocks/0", "ring"),
        "problem: blocks[0]: needs ring: the layout plan says this group encloses other groups"
    );
    assert!(error_without(1, "/device_groups/0", "encloses")
        .starts_with("problem: blocks[0].ring: the layout plan's group encloses nothing"));

    // Nested and cyclic rings, and a block two rings claim.
    let (mut problem, plan, mut placement) = ringed();
    let mut nested = plan.clone();
    nested["device_groups"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "outer", "encloses": ["guard"]}));
    assert_eq!(
        evaluate(&problem, &nested, &placement).unwrap_err(),
        "layout plan: device_groups[5].encloses[0]: ring \"guard\" encloses other groups; nested rings are not supported"
    );
    // A cycle: the outer ring is itself enclosed by the ring it encloses.
    nested["device_groups"][0]["encloses"] = json!(["left", "right", "tail", "outer"]);
    assert_eq!(
        evaluate(&problem, &nested, &placement).unwrap_err(),
        "layout plan: device_groups[0].encloses[3]: ring \"outer\" encloses other groups; nested rings are not supported"
    );
    // The same cycle with the outer ring first in the plan.
    let mut swapped = nested.clone();
    swapped["device_groups"].as_array_mut().unwrap().swap(0, 5);
    assert_eq!(
        evaluate(&problem, &swapped, &placement).unwrap_err(),
        "layout plan: device_groups[0].encloses[0]: ring \"guard\" encloses other groups; nested rings are not supported"
    );
    // Two rings claim one block.
    let mut twice = plan.clone();
    twice["device_groups"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "second", "encloses": ["tail", "cap"]}));
    problem["blocks"].as_array_mut().unwrap().push(json!({
        "id": "second", "bbox": {"x0": 0, "y0": 0, "x1": 100, "y1": 100}, "ring": {"wall": 5, "clearance": 0}
    }));
    placement["blocks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "second", "x": 0, "y": 1000}));
    assert_eq!(
        evaluate(&problem, &twice, &placement).unwrap_err(),
        "layout plan: device_groups[5].encloses[0]: \"tail\" is already enclosed by ring \"guard\""
    );
}
