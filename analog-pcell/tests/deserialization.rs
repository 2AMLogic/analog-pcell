//! Read the published JSON formats as a downstream Rust consumer would.

use analog_pcell::{
    Axis, Dummies, Edge, InputError, LayoutPlan, Orientation, PatternRequest, Placement, Problem,
    Rect, PLAN_SCHEMA,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::fmt::Debug;

fn check_document<T: DeserializeOwned + PartialEq + Debug>(
    parse: fn(&str) -> Result<T, InputError>,
    valid: &str,
    positional: &str,
) {
    let from_reader: T = serde_json::from_reader(valid.as_bytes()).unwrap();
    assert_eq!(from_reader, parse(valid).unwrap());
    assert_eq!(parse(positional).unwrap_err().path, ".");
    assert!(serde_json::from_reader::<_, T>(positional.as_bytes()).is_err());
}

#[test]
fn document_readers_agree_on_objects_and_positional_arrays() {
    check_document(
        Problem::from_json,
        include_str!("fixtures/symmetry/problem.json"),
        r#"["analog-pcell.problem/1",1,"plan.json",[],0,[],[],[],[],[],null,[]]"#,
    );
    check_document(
        Placement::from_json,
        include_str!("fixtures/symmetry/pass.json"),
        r#"["analog-pcell.placement/1",1,[{"id":"m","x":0,"y":0}],[]]"#,
    );
    check_document(
        LayoutPlan::from_json,
        include_str!("fixtures/plan.json"),
        r#"["klt.layout_plan.request/1",[{"id":"m"}],[],[]]"#,
    );
    check_document(
        PatternRequest::from_json,
        include_str!("fixtures/pattern/request.json"),
        r#"["analog-pcell.pattern_request/1",[{"id":"a","units":2}],{"min":1,"max":1},"none"]"#,
    );
    assert!(serde_json::from_reader::<_, analog_pcell::PatternRows>(b"[1,1]".as_slice()).is_err());
    assert!(serde_json::from_reader::<_, Rect>(b"[0,0,10,10]".as_slice()).is_err());
}

fn check_enum<T: DeserializeOwned + Serialize + PartialEq + Debug>(value: T, spelling: &str) {
    let string = format!(r#""{spelling}""#);
    assert_eq!(serde_json::to_string(&value).unwrap(), string);
    assert_eq!(
        serde_json::from_reader::<_, T>(string.as_bytes()).unwrap(),
        value
    );
    let tagged = format!(r#"{{"{spelling}":null}}"#);
    assert!(serde_json::from_reader::<_, T>(tagged.as_bytes()).is_err());
}

#[test]
fn standalone_enums_use_the_documented_strings() {
    check_enum(Axis::Vertical, "vertical");
    check_enum(Axis::Horizontal, "horizontal");
    check_enum(Edge::Left, "left");
    check_enum(Edge::Right, "right");
    check_enum(Edge::Bottom, "bottom");
    check_enum(Edge::Top, "top");
    check_enum(Edge::CenterX, "center_x");
    check_enum(Edge::CenterY, "center_y");
    check_enum(Orientation::None, "none");
    check_enum(Orientation::MirrorX, "mirror_x");
    check_enum(Orientation::MirrorY, "mirror_y");
    check_enum(Orientation::Rotate180, "rotate_180");
    check_enum(Dummies::None, "none");
    check_enum(Dummies::Fill, "fill");
    check_enum(Dummies::Ends, "ends");
    check_enum(Dummies::Ring, "ring");
}

#[test]
fn a_pattern_request_reads_back_with_its_dummy_rule() {
    let text = include_str!("fixtures/pattern/request.json");
    let request = PatternRequest::from_json(text).unwrap();
    assert_eq!(request.dummies, Dummies::Fill);
    assert_eq!(
        PatternRequest::from_json(&serde_json::to_string(&request).unwrap()).unwrap(),
        request
    );
    let bare = PatternRequest::from_json(
        r#"{"schema":"analog-pcell.pattern_request/1","devices":[{"id":"a","units":1}],"rows":{"min":1,"max":1}}"#,
    )
    .unwrap();
    assert_eq!(bare.dummies, Dummies::None);
    let saved = serde_json::to_string(&PatternRequest {
        dummies: Dummies::None,
        ..bare.clone()
    })
    .unwrap();
    assert_eq!(PatternRequest::from_json(&saved).unwrap(), bare);
}

#[test]
fn optional_plan_strings_distinguish_omission_from_null() {
    let omitted = r#"{"device_groups":[{"id":"m"}]}"#;
    let declared = r#"{"schema":"klt.layout_plan.request/1","device_groups":[{"id":"m","orientation":"none"}]}"#;
    for (text, schema, orientation) in [
        (omitted, None, None),
        (declared, Some(PLAN_SCHEMA), Some(Orientation::None)),
    ] {
        let plan = LayoutPlan::from_json(text).unwrap();
        assert_eq!(plan.schema.as_deref(), schema);
        assert_eq!(plan.device_groups[0].orientation, orientation);
        assert_eq!(
            serde_json::from_reader::<_, LayoutPlan>(text.as_bytes()).unwrap(),
            plan
        );
    }

    for (text, path) in [
        (r#"{"schema":null,"device_groups":[{"id":"m"}]}"#, "schema"),
        (
            r#"{"device_groups":[{"id":"m","orientation":null}]}"#,
            "device_groups[0].orientation",
        ),
    ] {
        let error = LayoutPlan::from_json(text).unwrap_err();
        assert_eq!(error.path, path);
        assert!(error.message.contains("expected a string"), "{error}");
        assert!(serde_json::from_reader::<_, LayoutPlan>(text.as_bytes()).is_err());
    }
}

#[test]
fn a_saved_problem_reads_back_with_and_without_an_outline() {
    for (text, outlined) in [
        (include_str!("fixtures/symmetry/problem.json"), false),
        (include_str!("fixtures/outline/problem.json"), true),
    ] {
        let problem = Problem::from_json(text).unwrap();
        assert_eq!(problem.outline.is_some(), outlined);
        let saved = serde_json::to_string(&problem).unwrap();
        assert_eq!(saved.contains(r#""outline""#), outlined);
        assert_eq!(Problem::from_json(&saved).unwrap(), problem);
    }
}

#[test]
fn a_problem_with_variants_and_its_placement_read_back() {
    let problem = Problem::from_json(include_str!("fixtures/place/variant/problem.json")).unwrap();
    let left = &problem.blocks[0];
    assert_eq!(left.bbox, None);
    assert_eq!(left.variants.len(), 2);
    assert_eq!(left.variants[0].variant_id, "f2");
    assert_eq!(
        left.variants[0].params,
        Some(serde_json::json!({"fingers": 2}))
    );
    assert!(left.variants[1].bbox.x0 < left.variants[1].bbox.x1);
    let saved = serde_json::to_string(&problem).unwrap();
    assert!(!saved.contains("\"bbox\":null"), "{saved}");
    assert!(saved.contains(r#""variants""#));
    assert_eq!(Problem::from_json(&saved).unwrap(), problem);
    assert_eq!(
        serde_json::from_reader::<_, Problem>(saved.as_bytes()).unwrap(),
        problem
    );

    // The rigid plan of the same fixture reads back with neither field.
    let rigid = Problem::from_json(include_str!("fixtures/place/problem.json")).unwrap();
    let saved = serde_json::to_string(&rigid).unwrap();
    assert!(!saved.contains("\"variants\""), "{saved}");

    let text = r#"{"schema":"analog-pcell.placement/1","dbu_nm":1,
        "blocks":[{"id":"left","x":0,"y":0,"variant_id":"f2"},
                  {"id":"right","x":20,"y":0,"orientation":"mirror_x","variant_id":"f2"},
                  {"id":"tail","x":0,"y":8}],"axes":[]}"#;
    let placement = Placement::from_json(text).unwrap();
    assert_eq!(placement.blocks[0].variant_id.as_deref(), Some("f2"));
    assert_eq!(placement.blocks[2].variant_id, None);
    let saved = serde_json::to_string(&placement).unwrap();
    assert!(saved.contains("\"variant_id\""));
    assert!(!saved.contains("\"variant_id\":null"), "{saved}");
    assert_eq!(Placement::from_json(&saved).unwrap(), placement);
}
