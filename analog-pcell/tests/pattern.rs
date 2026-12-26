//! The pattern generator against closed-form centroids, an exhaustive
//! enumeration of its own and a committed report.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::process::{Command, Output};

use analog_pcell::{
    measure, pattern, DeviceReport, Document, Dummies, Fraction, InputError, Measurements, Method,
    Moments, Offset, PairMismatch, Pattern, PatternOptions, PatternReport, PatternRequest, Search,
    EMPTY, MAX_DEVICES, MAX_EXACT_STEPS, MAX_PAIRS, MAX_UNITS, PATTERN_REQUEST_SCHEMA,
    PATTERN_SCHEMA,
};

const MARKS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
        .args(args)
        .output()
        .unwrap()
}

fn pattern_command(request: &str, extra: &[&str]) -> Output {
    let mut args = vec!["pattern", "--request", request];
    args.extend_from_slice(extra);
    run(&args)
}

fn from_json(text: &str) -> PatternRequest {
    PatternRequest::from_json(text)
        .map_err(|e: InputError| e.to_string())
        .unwrap()
}

fn request(devices: &[(&str, usize)], rows: (usize, usize)) -> PatternRequest {
    let devices: Vec<String> = devices
        .iter()
        .map(|(id, units)| format!(r#"{{"id": "{id}", "units": {units}}}"#))
        .collect();
    from_json(&format!(
        r#"{{"schema": "{PATTERN_REQUEST_SCHEMA}", "devices": [{}], "rows": {{"min": {}, "max": {}}}}}"#,
        devices.join(","),
        rows.0,
        rows.1
    ))
}

fn generate(request: &PatternRequest, search: Search) -> PatternReport {
    pattern(request, &PatternOptions { search })
        .map_err(|e: InputError| e.to_string())
        .unwrap()
}

fn fraction(numerator: i128, denominator: i128) -> Fraction {
    Fraction {
        numerator,
        denominator,
    }
}

fn zero() -> Fraction {
    fraction(0, 1)
}

fn text(report: &PatternReport) -> String {
    report.pattern.matrix.join("/")
}

fn drawn(matrix: &[&str]) -> Pattern {
    Pattern {
        rows: matrix.len(),
        columns: matrix[0].chars().count(),
        matrix: matrix.iter().map(|row| (*row).to_owned()).collect(),
    }
}

fn judged(request: &PatternRequest, matrix: &[&str]) -> Measurements {
    measure(request, &drawn(matrix))
        .map_err(|e: InputError| e.to_string())
        .unwrap()
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.unsigned_abs(), b.unsigned_abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a as i128
}

fn reduced(num: i128, den: i128) -> Fraction {
    let g = gcd(num, den);
    fraction(num / g, den / g)
}

fn difference(a: Fraction, b: Fraction) -> Fraction {
    reduced(
        a.numerator * b.denominator - b.numerator * a.denominator,
        a.denominator * b.denominator,
    )
}

#[test]
fn two_devices_of_two_units_cross_couple_in_a_square() {
    let request = request(&[("a", 2), ("b", 2)], (2, 2));
    let report = generate(&request, Search::Auto);
    assert_eq!(report.schema, PATTERN_SCHEMA);
    assert_eq!(report.method, Method::Exact);
    assert_eq!(report.max_exact_steps, MAX_EXACT_STEPS);
    assert_eq!(text(&report), "AB/BA");
    assert_eq!((report.pattern.rows, report.pattern.columns), (2, 2));
    let (half, quarter) = (fraction(1, 2), fraction(1, 4));
    let centred = Offset {
        x: zero(),
        y: zero(),
    };
    assert_eq!(
        report.measurements,
        Measurements {
            offset: zero(),
            quadratic: quarter,
            dispersion: half,
            devices: [
                DeviceReport {
                    id: "a".to_owned(),
                    mark: 'A',
                    units: 2,
                    centroid: centred,
                    dispersion: half,
                    quadratic: Moments {
                        xx: quarter,
                        xy: fraction(-1, 4),
                        yy: quarter,
                    },
                },
                DeviceReport {
                    id: "b".to_owned(),
                    mark: 'B',
                    units: 2,
                    centroid: centred,
                    dispersion: half,
                    quadratic: Moments {
                        xx: quarter,
                        xy: quarter,
                        yy: quarter,
                    },
                },
            ]
            .to_vec(),
            pairs: [PairMismatch {
                a: "a".to_owned(),
                b: "b".to_owned(),
                offset: centred,
                squared: zero(),
                quadratic: Moments {
                    xx: zero(),
                    xy: fraction(-1, 2),
                    yy: zero(),
                },
                quadratic_squared: quarter,
            }]
            .to_vec(),
        }
    );
    assert_eq!(report.measurements, judged(&request, &["AB", "BA"]));
}

#[test]
fn two_devices_of_two_units_interdigitate_in_a_row() {
    let request = request(&[("a", 2), ("b", 2)], (1, 1));
    let exact = generate(&request, Search::Auto);
    assert_eq!(exact.method, Method::Exact);
    assert_eq!(exact.pattern, drawn(&["ABBA"]));
    assert_eq!(exact.measurements.offset, zero());
    assert_eq!(exact.measurements.dispersion, fraction(9, 4));
    let built = generate(&request, Search::Constructive);
    assert_eq!(built.method, Method::Constructive);
    assert_eq!(built.pattern, drawn(&["BAAB"]));
    assert_eq!(built.measurements.offset, exact.measurements.offset);
    assert_eq!(built.measurements.quadratic, exact.measurements.quadratic);
    assert_eq!(built.measurements.dispersion, exact.measurements.dispersion);
}

#[test]
fn one_to_three_in_a_full_square_reports_the_smallest_offset() {
    let request = request(&[("a", 1), ("b", 3)], (2, 2));
    let report = generate(&request, Search::Auto);
    assert_eq!(report.method, Method::Exact);
    assert_eq!(text(&report), "AB/BB");
    assert_eq!(report.measurements.offset, fraction(8, 9));
    let pair = &report.measurements.pairs[0];
    assert_eq!(pair.squared, fraction(8, 9));
    assert_eq!(
        pair.offset,
        Offset {
            x: fraction(-2, 3),
            y: fraction(2, 3),
        }
    );
    let (a, b) = (
        &report.measurements.devices[0],
        &report.measurements.devices[1],
    );
    assert_eq!(
        a.centroid,
        Offset {
            x: fraction(-1, 2),
            y: fraction(1, 2),
        }
    );
    assert_eq!(a.dispersion, zero());
    assert_eq!(
        b.centroid,
        Offset {
            x: fraction(1, 6),
            y: fraction(-1, 6),
        }
    );
    assert_eq!(b.dispersion, fraction(4, 9));
    assert_eq!(
        b.quadratic,
        Moments {
            xx: fraction(1, 4),
            xy: fraction(1, 12),
            yy: fraction(1, 4),
        }
    );
    assert_eq!(pair.quadratic.xy, fraction(-1, 3));
    let (best, symbols) = Brute::new(2, 2, &[1, 3]).run();
    assert_eq!(best.offset, (8, 9));
    assert_eq!(report.pattern.matrix, matrix(2, 2, &symbols));
    assert_eq!(
        report.measurements,
        measure(&request, &report.pattern).unwrap()
    );
}

#[test]
fn a_ratio_that_cannot_reach_zero_reports_its_smallest_offset() {
    let request = request(&[("a", 1), ("b", 2)], (2, 2));
    let report = generate(&request, Search::Auto);
    assert_eq!(text(&report), "AB/B.");
    assert_eq!(report.measurements.offset, fraction(1, 2));
    assert_eq!(
        report.measurements.pairs[0].offset,
        Offset {
            x: fraction(-1, 2),
            y: fraction(1, 2),
        }
    );
    let (best, _) = Brute::new(2, 2, &[1, 2]).run();
    assert_eq!(best.offset, (1, 2));

    let filled = from_json(
        r#"{"schema": "analog-pcell.pattern_request/1",
            "devices": [{"id": "a", "units": 1}, {"id": "b", "units": 2}],
            "rows": {"min": 2, "max": 2}, "dummies": "fill"}"#,
    );
    assert_eq!(filled.dummies, Dummies::Fill);
    let filled = generate(&filled, Search::Auto);
    assert_eq!(text(&filled), "AB/B#");
    assert_eq!(filled.measurements, report.measurements);
}

/// The devices, the row count, then the squared centroid offset of the
/// exhaustive pattern and of the constructive one: their gap, recorded.
/// Every array has at most twelve units and at most 369 600 ways to place
/// them. The constructive pattern is exactly as good in nine of the
/// fourteen arrays, among them every array whose devices all have even
/// numbers of units. Its largest gap is 4/9 square pitches, for devices of
/// three units each, which it splits about pairs the exhaustive pattern
/// does not need.
#[test]
fn the_constructive_pattern_is_compared_with_enumeration_up_to_twelve_units() {
    let cases: &[Case] = &[
        (&[("a", 2), ("b", 2)], 2, (0, 1), (0, 1)),
        (&[("a", 2), ("b", 2)], 1, (0, 1), (0, 1)),
        (&[("a", 1), ("b", 3)], 2, (8, 9), (8, 9)),
        (&[("a", 1), ("b", 2)], 2, (1, 2), (1, 2)),
        (&[("a", 1), ("b", 1), ("c", 2)], 2, (5, 4), (2, 1)),
        (&[("a", 1), ("b", 1), ("c", 1)], 2, (2, 1), (2, 1)),
        (&[("a", 2), ("b", 3)], 2, (1, 36), (1, 36)),
        (&[("a", 1), ("b", 2), ("c", 4)], 1, (0, 1), (0, 1)),
        (&[("a", 1), ("b", 2), ("c", 4)], 3, (0, 1), (0, 1)),
        (&[("a", 3), ("b", 3), ("c", 3)], 3, (0, 1), (4, 9)),
        (&[("a", 2), ("b", 2), ("c", 2), ("d", 2)], 3, (0, 1), (0, 1)),
        (&[("a", 6), ("b", 6)], 2, (0, 1), (0, 1)),
        (&[("a", 5), ("b", 5), ("c", 1), ("d", 1)], 3, (1, 1), (1, 1)),
        (&[("a", 3), ("b", 3), ("c", 3), ("d", 3)], 4, (1, 9), (5, 9)),
    ];
    for (devices, rows, exact_offset, built_offset) in cases {
        let request = request(devices, (*rows, *rows));
        let total: usize = devices.iter().map(|d| d.1).sum();
        let columns = total.div_ceil(*rows);
        let exact = generate(&request, Search::Exact);
        let built = generate(&request, Search::Constructive);
        assert_eq!(exact.method, Method::Exact, "{devices:?}");
        assert_eq!(built.method, Method::Constructive, "{devices:?}");
        assert_eq!(
            exact.measurements.offset,
            fraction(exact_offset.0, exact_offset.1),
            "{devices:?}"
        );
        assert_eq!(
            built.measurements.offset,
            fraction(built_offset.0, built_offset.1),
            "{devices:?}"
        );
        assert!(
            built.measurements.offset >= exact.measurements.offset,
            "{devices:?}"
        );
        let counts: Vec<usize> = devices.iter().map(|d| d.1).collect();
        let (best, symbols) = Brute::new(*rows, columns, &counts).run();
        assert_eq!(
            exact.measurements.offset,
            fraction(best.offset.0, best.offset.1),
            "{devices:?}"
        );
        assert_eq!(
            exact.measurements.quadratic,
            fraction(best.quadratic.0, best.quadratic.1),
            "{devices:?}"
        );
        assert_eq!(
            exact.measurements.dispersion,
            fraction(best.dispersion.0, best.dispersion.1),
            "{devices:?}"
        );
        assert_eq!(
            exact.pattern.matrix,
            matrix(devices.len(), columns, &symbols),
            "{devices:?}"
        );
        assert_eq!(
            measure(&request, &built.pattern).unwrap(),
            built.measurements,
            "{devices:?}"
        );
    }
}

#[test]
fn linear_residuals_match_a_direct_sum_over_unit_positions() {
    let cases: [(Devices, (usize, usize)); 4] = [
        (&[("a", 1), ("b", 3)], (2, 2)),
        (&[("a", 1), ("b", 2), ("c", 4)], (1, 4)),
        (&[("a", 3), ("b", 5)], (2, 2)),
        (&[("a", 2), ("b", 2), ("c", 3), ("d", 3)], (1, 4)),
    ];
    for (devices, rows) in cases {
        for search in [Search::Exact, Search::Constructive] {
            let request = request(devices, rows);
            let report = generate(&request, search);
            let columns = report.pattern.columns as i128;
            for (d, device) in report.measurements.devices.iter().enumerate() {
                let (mut sx, mut sy, mut sxx, mut sxy, mut syy) = (0, 0, 0, 0, 0);
                let mut cells = Vec::new();
                for (row, line) in report.pattern.matrix.iter().enumerate() {
                    for (col, mark) in line.chars().enumerate() {
                        if mark == MARKS[d] as char {
                            let x = 2 * col as i128 - (columns - 1);
                            let y = (report.pattern.rows - 1) as i128 - 2 * row as i128;
                            sx += x;
                            sy += y;
                            sxx += x * x;
                            sxy += x * y;
                            syy += y * y;
                            cells.push((x, y));
                        }
                    }
                }
                let n = device.units as i128;
                assert_eq!(cells.len() as i128, n);
                assert_eq!(
                    device.centroid.x,
                    reduced(sx, 2 * n),
                    "{devices:?} {search:?}"
                );
                assert_eq!(device.centroid.y, reduced(sy, 2 * n));
                assert_eq!(device.quadratic.xx, reduced(sxx, 4 * n));
                assert_eq!(device.quadratic.xy, reduced(sxy, 4 * n));
                assert_eq!(device.quadratic.yy, reduced(syy, 4 * n));
                let spread: i128 = cells
                    .iter()
                    .map(|&(x, y)| (n * x - sx).pow(2) + (n * y - sy).pow(2))
                    .sum();
                assert_eq!(device.dispersion, reduced(spread, 4 * n.pow(3)));
            }
            for pair in &report.measurements.pairs {
                let device = |id: &str| {
                    report
                        .measurements
                        .devices
                        .iter()
                        .find(|d| d.id == id)
                        .unwrap()
                };
                let (a, b) = (device(&pair.a), device(&pair.b));
                assert_eq!(pair.offset.x, difference(a.centroid.x, b.centroid.x));
                assert_eq!(pair.offset.y, difference(a.centroid.y, b.centroid.y));
                assert_eq!(
                    pair.quadratic.xx,
                    difference(a.quadratic.xx, b.quadratic.xx)
                );
                assert_eq!(
                    pair.quadratic.xy,
                    difference(a.quadratic.xy, b.quadratic.xy)
                );
                assert_eq!(
                    pair.quadratic.yy,
                    difference(a.quadratic.yy, b.quadratic.yy)
                );
            }
        }
    }
}

#[test]
fn a_non_centroid_pattern_fails_the_zero_offset_assertion() {
    let request = request(&[("a", 2), ("b", 2)], (1, 1));
    assert_eq!(judged(&request, &["ABBA"]).offset, zero());
    assert_eq!(judged(&request, &["BAAB"]).offset, zero());
    for matrix in [
        &["AABB"][..],
        &["ABAB"][..],
        &["BABA"][..],
        &["AB.B.A"][..],
        &["AB..AB"][..],
    ] {
        assert!(judged(&request, matrix).offset > zero(), "{matrix:?}");
    }
    let split = judged(&request, &["AB", "AB"]);
    assert_eq!(
        split.offset,
        fraction(1, 1),
        "the devices share a column, not a row"
    );
    let diagonal = judged(&request, &["AB", "BA"]);
    assert_eq!(diagonal.offset, zero());
    assert_eq!(diagonal.dispersion, fraction(1, 2));
    let row = judged(&request, &["ABBA"]);
    assert_eq!(row.dispersion, fraction(9, 4));
    assert_eq!(judged(&request, &["AB..BA"]).dispersion, fraction(25, 4));
    assert_eq!(
        judged(&request, &["A", "B", "B", "A"]).offset,
        zero(),
        "read downwards"
    );
}

#[test]
fn dummies_frame_the_pattern_and_count_in_nothing() {
    let plain = generate(&request(&[("a", 2), ("b", 2)], (1, 1)), Search::Auto);
    let framed = from_json(
        r#"{"schema": "analog-pcell.pattern_request/1",
            "devices": [{"id": "a", "units": 2}, {"id": "b", "units": 2}],
            "rows": {"min": 1, "max": 1}, "dummies": "ends"}"#,
    );
    assert_eq!(framed.dummies, Dummies::Ends);
    assert_eq!(
        PatternRequest::from_json(&serde_json::to_string(&framed).unwrap()).unwrap(),
        framed
    );
    let ends = generate(&framed, Search::Auto);
    assert_eq!(ends.pattern, drawn(&["#ABBA#"]));
    assert_eq!(ends.measurements, plain.measurements);
    let ring = generate(
        &from_json(
            r#"{"schema": "analog-pcell.pattern_request/1",
                "devices": [{"id": "a", "units": 2}, {"id": "b", "units": 2}],
                "rows": {"min": 1, "max": 1}, "dummies": "ring"}"#,
        ),
        Search::Auto,
    );
    assert_eq!(ring.pattern, drawn(&["######", "#ABBA#", "######"]));
    assert_eq!(ring.measurements, plain.measurements);
    let hole = generate(&request(&[("a", 1), ("b", 2)], (1, 1)), Search::Auto);
    assert_eq!(hole.pattern, drawn(&["BAB"]));
    assert_eq!(hole.measurements.offset, zero());
    let singles = generate(
        &request(&[("a", 1), ("b", 1), ("c", 1)], (1, 1)),
        Search::Auto,
    );
    assert_eq!(singles.pattern, drawn(&["ABC"]));
    assert_eq!(singles.measurements.offset, fraction(4, 1));
}

#[test]
fn larger_arrays_take_the_constructive_method_and_keep_even_devices_centred() {
    let square = request(&[("a", 10), ("b", 10), ("c", 10), ("d", 10)], (4, 4));
    let report = generate(&square, Search::Auto);
    assert_eq!(report.method, Method::Constructive);
    assert_eq!((report.pattern.rows, report.pattern.columns), (4, 10));
    assert_eq!(report.measurements.offset, zero());
    for device in &report.measurements.devices {
        assert_eq!(device.centroid.x.numerator, 0);
        assert_eq!(device.centroid.y.numerator, 0);
    }
    assert!(report.measurements.quadratic < fraction(4, 1));
    assert_eq!(
        measure(&square, &report.pattern).unwrap(),
        report.measurements
    );

    let stacked = generate(&request(&[("a", 16), ("b", 8)], (1, 3)), Search::Auto);
    assert_eq!(stacked.method, Method::Exact);
    assert_eq!(text(&stacked), "AAABBABA/BABAAAAA/ABAAABAB");
    assert_eq!(stacked.measurements.offset, zero());
    assert!(stacked.measurements.quadratic < fraction(1, 1));
    let banks = generate(
        &request(&[("a", 16), ("b", 8)], (3, 3)),
        Search::Constructive,
    );
    assert_eq!(banks.method, Method::Constructive);
    assert_eq!(banks.measurements.offset, zero());
    assert!(stacked.measurements.quadratic <= banks.measurements.quadratic);

    let single = generate(&request(&[("a", 1)], (1, 1)), Search::Auto);
    assert_eq!(single.pattern, drawn(&["A"]));
    assert!(single.measurements.pairs.is_empty());
    assert_eq!(single.measurements.offset, zero());
    assert_eq!(single.measurements.quadratic, zero());
    assert_eq!(single.measurements.dispersion, zero());
}

#[test]
fn the_exhaustive_search_stays_within_its_bound_on_its_work() {
    let lone = |units: usize| request(&[("a", units)], (3, 3));
    let within = generate(&lone(286), Search::Auto);
    assert_eq!(within.method, Method::Exact);
    assert_eq!((within.pattern.rows, within.pattern.columns), (3, 96));
    assert_eq!(within.measurements.offset, zero());
    let beyond = generate(&lone(400), Search::Auto);
    assert_eq!(beyond.method, Method::Constructive);
    assert_eq!((beyond.pattern.rows, beyond.pattern.columns), (3, 134));
    assert_eq!(beyond.measurements.offset, zero());
}

#[test]
fn the_report_bytes_are_pinned_and_repeatable() {
    let case = fixtures().join("pattern").join("request.json");
    let case = case.to_str().unwrap();
    let first = pattern_command(case, &[]);
    let second = pattern_command(case, &[]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(
        first.stdout,
        std::fs::read(fixtures().join("pattern").join("report.json")).unwrap()
    );
    let report: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(report["schema"], PATTERN_SCHEMA);
    assert_eq!(report["method"], "exact");
    assert_eq!(
        report["pattern"]["matrix"],
        serde_json::json!(["CB#", "CAC", "#BC"])
    );
    assert_eq!(
        report["offset"],
        serde_json::json!({"numerator": 0, "denominator": 1})
    );
    let library = generate(
        &from_json(&std::fs::read_to_string(case).unwrap()),
        Search::Auto,
    );
    assert_eq!(serde_json::to_value(&library).unwrap(), report);
}

#[test]
fn requests_are_validated_by_path() {
    let valid = request(&[("a", 2)], (1, 1));
    assert_eq!(valid.devices.len(), 1);
    assert_eq!(valid.dummies, Dummies::None);
    for (text, path) in [
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 2}], "rows": {"min": 1, "max": 1}, "colour": "red"}"#,
            "colour",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 2}], "rows": {"min": 1, "max": 1}, "dummies": "border"}"#,
            "dummies",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 2}], "rows": [1, 1]}"#,
            "rows",
        ),
        (
            r#"["analog-pcell.pattern_request/1", [{"id": "a", "units": 2}], {"min": 1, "max": 1}, "none"]"#,
            ".",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 2.5}], "rows": {"min": 1, "max": 1}}"#,
            "devices[0].units",
        ),
    ] {
        let error = PatternRequest::from_json(text).unwrap_err();
        assert_eq!(error.path, path, "{text}");
        assert_eq!(error.document, Document::PatternRequest);
        assert!(
            error
                .to_string()
                .starts_with(&format!("pattern request: {path}: ")),
            "{error}"
        );
    }
    for (text, path) in [
        (
            r#"{"schema": "analog-pcell.problem/1", "devices": [{"id": "a", "units": 2}], "rows": {"min": 1, "max": 1}}"#,
            "schema",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [], "rows": {"min": 1, "max": 1}}"#,
            "devices",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 2}], "rows": {"min": 0, "max": 1}}"#,
            "rows.min",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 2}], "rows": {"min": 2, "max": 1}}"#,
            "rows.max",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 0}], "rows": {"min": 1, "max": 1}}"#,
            "devices[0].units",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 2}, {"id": "a", "units": 1}], "rows": {"min": 1, "max": 1}}"#,
            "devices[1].id",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "", "units": 2}], "rows": {"min": 1, "max": 1}}"#,
            "devices[0].id",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 2048}, {"id": "b", "units": 2049}], "rows": {"min": 1, "max": 1}}"#,
            "devices",
        ),
        (
            r#"{"schema": "analog-pcell.pattern_request/1", "devices": [{"id": "a", "units": 1}], "rows": {"min": 1, "max": 4097}}"#,
            "rows.max",
        ),
    ] {
        let request = from_json(text);
        let error = pattern(
            &request,
            &PatternOptions {
                search: Search::Auto,
            },
        )
        .unwrap_err();
        assert_eq!(error.path, path, "{text}");
        assert_eq!(error.document, Document::PatternRequest);
        assert!(
            error
                .to_string()
                .starts_with(&format!("pattern request: {path}: ")),
            "{error}"
        );
    }
    let many = |count: usize| {
        from_json(&format!(
            r#"{{"schema": "analog-pcell.pattern_request/1", "rows": {{"min": 1, "max": 1}},
                "devices": [{}]}}"#,
            (0..count)
                .map(|i| format!(r#"{{"id": "d{i}", "units": 1}}"#))
                .collect::<Vec<_>>()
                .join(",")
        ))
    };
    let report = generate(&many(MAX_DEVICES), Search::Auto);
    assert_eq!(report.measurements.devices.len(), MAX_DEVICES);
    assert_eq!(report.measurements.pairs.len(), MAX_PAIRS);
    assert_eq!(MAX_PAIRS, MAX_DEVICES * (MAX_DEVICES - 1) / 2);
    let error = pattern(
        &many(MAX_DEVICES + 1),
        &PatternOptions {
            search: Search::Auto,
        },
    )
    .unwrap_err();
    assert_eq!(error.path, "devices");
    assert_eq!(
        rejected(format!(
            r#"{{"schema": "analog-pcell.pattern_request/1", "devices": [{{"id": "a", "units": 1}}],
                "rows": {{"min": 1, "max": {}}}}}"#,
            MAX_UNITS + 1
        )),
        "rows.max"
    );
    let huge = from_json(&format!(
        r#"{{"schema": "analog-pcell.pattern_request/1", "rows": {{"min": 1, "max": 1}},
            "devices": [{{"id": "a", "units": {}}}]}}"#,
        usize::MAX
    ));
    let error = pattern(
        &huge,
        &PatternOptions {
            search: Search::Auto,
        },
    )
    .unwrap_err();
    assert_eq!(error.path, "devices[0].units");
}

fn rejected(text: String) -> String {
    let request = from_json(&text);
    pattern(
        &request,
        &PatternOptions {
            search: Search::Auto,
        },
    )
    .unwrap_err()
    .path
}

#[test]
fn a_pattern_is_judged_against_its_request() {
    let request = request(&[("a", 2), ("b", 2)], (1, 1));
    assert!(measure(&request, &drawn(&["ABBA"])).is_ok());
    assert!(measure(&request, &drawn(&["AB", "BA"])).is_ok());
    for (matrix, path) in [
        (vec!["ABBC"], "matrix[0][3]"),
        (vec!["AAA", "BBB"], "matrix"),
        (vec!["ABB#"], "matrix[0][3]"),
        (vec!["AB", "BA", "AB"], "matrix"),
        (vec!["ABBA", "ABBA"], "matrix"),
    ] {
        let error = measure(&request, &drawn(&matrix)).unwrap_err();
        assert_eq!(error.path, path, "{matrix:?}");
        assert_eq!(error.document, Document::Pattern);
        assert!(
            error.to_string().starts_with(&format!("pattern: {path}: ")),
            "{error}"
        );
    }
    let framed = from_json(
        r#"{"schema": "analog-pcell.pattern_request/1",
            "devices": [{"id": "a", "units": 2}, {"id": "b", "units": 2}],
            "rows": {"min": 1, "max": 1}, "dummies": "ends"}"#,
    );
    assert_eq!(
        measure(&framed, &drawn(&["#ABBA#"])).unwrap().offset,
        zero()
    );
    for bad in [
        &["ABBA"][..],
        &["#ABBA"][..],
        &["AABBA"][..],
        &["ABBA#"][..],
        &["#ABB."][..],
    ] {
        assert!(measure(&framed, &drawn(bad)).is_err(), "{bad:?}");
    }
    let ring = from_json(
        r#"{"schema": "analog-pcell.pattern_request/1",
            "devices": [{"id": "a", "units": 2}, {"id": "b", "units": 2}],
            "rows": {"min": 1, "max": 1}, "dummies": "ring"}"#,
    );
    assert!(measure(&ring, &drawn(&["###", "#A#", "###"])).is_err());
    assert!(measure(&ring, &drawn(&["##", "##"])).is_err());
    for (pattern, path) in [
        (
            Pattern {
                rows: 0,
                columns: 0,
                matrix: Vec::new(),
            },
            "rows",
        ),
        (
            Pattern {
                rows: 1,
                columns: 2,
                matrix: vec!["A".to_owned()],
            },
            "matrix[0]",
        ),
        (
            Pattern {
                rows: 2,
                columns: 2,
                matrix: vec!["AB".to_owned(), "BA".to_owned(), "AB".to_owned()],
            },
            "matrix",
        ),
    ] {
        let error = measure(&request, &pattern).unwrap_err();
        assert_eq!(error.path, path);
        assert_eq!(error.document, Document::Pattern);
    }
}

#[test]
fn the_command_prints_a_report_or_explains_the_input() {
    let case = fixtures().join("pattern").join("request.json");
    let case = case.to_str().unwrap();
    assert_eq!(pattern_command(case, &[]).status.code(), Some(0));
    assert_eq!(pattern_command("absent.json", &[]).status.code(), Some(2));
    assert_eq!(
        pattern_command(case, &["--search", "exact"]).status.code(),
        Some(2)
    );
    assert_eq!(
        pattern_command(case, &["--request", case]).status.code(),
        Some(2)
    );
    assert_eq!(run(&["pattern"]).status.code(), Some(2));
    assert_eq!(run(&["patterns"]).status.code(), Some(2));
    let broken = fixtures().join("pattern").join("broken.json");
    std::fs::write(&broken, r#"{"schema": "analog-pcell.pattern_request/1"}"#).unwrap();
    let out = pattern_command(broken.to_str().unwrap(), &[]);
    std::fs::remove_file(&broken).unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap().trim(),
        "error: pattern request: .: missing field `devices` at line 1 column 44"
    );
    let usage = String::from_utf8(run(&["--help"]).stdout).unwrap();
    assert!(usage.contains("analog-pcell pattern --request <file>"));
    assert!(usage.contains("or a pattern,"));
}

#[test]
fn the_same_request_gives_the_same_report_and_every_list_is_bounded() {
    let request = request(
        &[
            ("a", 7),
            ("b", 5),
            ("c", 3),
            ("d", 2),
            ("e", 1),
            ("f", 4),
            ("g", 6),
        ],
        (1, 5),
    );
    let first = serde_json::to_string_pretty(&generate(&request, Search::Auto)).unwrap();
    let second = serde_json::to_string_pretty(&generate(&request, Search::Auto)).unwrap();
    assert_eq!(first, second);
    let report = generate(&request, Search::Auto);
    assert_eq!(report.measurements.devices.len(), 7);
    assert_eq!(report.measurements.pairs.len(), 21);
    assert!(report.measurements.pairs.len() <= MAX_PAIRS);
    assert_eq!(MAX_PAIRS, MAX_DEVICES * (MAX_DEVICES - 1) / 2);
    for device in &report.measurements.devices {
        assert!(device.dispersion >= zero());
        assert!(device.dispersion.denominator > 0);
    }
    for pair in &report.measurements.pairs {
        assert!(pair.squared >= zero());
        assert!(pair.quadratic_squared >= zero());
    }
    assert!(report.measurements.offset >= zero());
    assert!(report.measurements.quadratic >= zero());
    assert!(report.measurements.dispersion >= zero());
}

/// The matrix the generator draws for `symbols`, cells from the top left.
fn matrix(devices: usize, columns: usize, symbols: &[u8]) -> Vec<String> {
    symbols
        .chunks(columns)
        .map(|row| {
            row.iter()
                .map(|&s| {
                    if (s as usize) < devices {
                        MARKS[s as usize] as char
                    } else {
                        EMPTY
                    }
                })
                .collect()
        })
        .collect()
}

/// Devices by id and units.
type Devices = &'static [(&'static str, usize)];

/// A squared quantity as a fraction, compared by cross multiplication.
type Sq = (i128, i128);

/// The devices, the row count, and the offsets squared of the exhaustive
/// and the constructive pattern.
type Case = (Devices, usize, Sq, Sq);

fn less(a: Sq, b: Sq) -> Ordering {
    (a.0 * b.1).cmp(&(b.0 * a.1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    offset: Sq,
    quadratic: Sq,
    dispersion: Sq,
}

fn before(a: &Key, b: &Key) -> bool {
    for (x, y) in [
        (a.offset, b.offset),
        (a.quadratic, b.quadratic),
        (a.dispersion, b.dispersion),
    ] {
        match less(x, y) {
            Ordering::Less => return true,
            Ordering::Equal => {}
            Ordering::Greater => return false,
        }
    }
    false
}

fn reduce(value: Sq) -> Sq {
    let g = gcd(value.0, value.1);
    (value.0 / g, value.1 / g)
}

/// The exhaustive reference: every way to fill the cells, judged by sums read
/// off the unit positions directly, sharing nothing with the generator.
struct Brute {
    rows: usize,
    columns: usize,
    counts: Vec<usize>,
    best: Option<(Key, Vec<u8>)>,
}

impl Brute {
    fn new(rows: usize, columns: usize, counts: &[usize]) -> Self {
        Brute {
            rows,
            columns,
            counts: counts.to_vec(),
            best: None,
        }
    }

    fn run(mut self) -> (Key, Vec<u8>) {
        let cells = self.rows * self.columns;
        let mut symbols = vec![0; cells];
        let mut left = self.counts.clone();
        left.push(cells - self.counts.iter().sum::<usize>());
        self.walk(&mut symbols, &mut left, 0);
        self.best.take().expect("some way to fill the cells")
    }

    fn walk(&mut self, symbols: &mut [u8], left: &mut [usize], i: usize) {
        if i == symbols.len() {
            let key = self.judge(symbols);
            if self
                .best
                .as_ref()
                .is_none_or(|(best, _)| before(&key, best))
            {
                self.best = Some((key, symbols.to_vec()));
            }
            return;
        }
        for s in 0..left.len() {
            if left[s] > 0 {
                left[s] -= 1;
                symbols[i] = s as u8;
                self.walk(symbols, left, i + 1);
                left[s] += 1;
            }
        }
    }

    /// The key of a finished pattern from direct sums over its unit cells.
    fn judge(&self, symbols: &[u8]) -> Key {
        let devices = self.counts.len();
        let mut sums = vec![[0i128; 5]; devices];
        for (i, &s) in symbols.iter().enumerate() {
            if let Some(sum) = sums.get_mut(s as usize) {
                let (row, col) = (i / self.columns, i % self.columns);
                let x = 2 * col as i128 - (self.columns as i128 - 1);
                let y = (self.rows as i128 - 1) - 2 * row as i128;
                *sum = [
                    sum[0] + x,
                    sum[1] + y,
                    sum[2] + x * x,
                    sum[3] + x * y,
                    sum[4] + y * y,
                ];
            }
        }
        let mut key = Key {
            offset: (0, 1),
            quadratic: (0, 1),
            dispersion: (0, 1),
        };
        for (d, &[sx, sy, sxx, sxy, syy]) in sums.iter().enumerate() {
            let n = self.counts[d] as i128;
            let spread = ((sxx + syy) * n - sx * sx - sy * sy, 4 * n * n);
            if less(key.dispersion, spread) == Ordering::Less {
                key.dispersion = spread;
            }
            for (e, &[tx, ty, txx, txy, tyy]) in sums.iter().enumerate().skip(d + 1) {
                let m = self.counts[e] as i128;
                let (dx, dy) = (sx * m - tx * n, sy * m - ty * n);
                let (ax, ay, az) = (sxx * m - txx * n, sxy * m - txy * n, syy * m - tyy * n);
                let offset = (dx * dx + dy * dy, 4 * n * n * m * m);
                let quadratic = (ax * ax + ay * ay + az * az, 16 * n * n * m * m);
                if less(key.offset, offset) == Ordering::Less {
                    key.offset = offset;
                }
                if less(key.quadratic, quadratic) == Ordering::Less {
                    key.quadratic = quadratic;
                }
            }
        }
        Key {
            offset: reduce(key.offset),
            quadratic: reduce(key.quadratic),
            dispersion: reduce(key.dispersion),
        }
    }
}

#[test]
fn the_largest_values_are_right_at_the_array_limits() {
    let request = request(&[("a", 2047), ("b", 1023), ("c", 1025)], (4096, 4096));
    let bands = [
        (255, "BB"),
        (1, ".B"),
        (1024, ".."),
        (256, "CC"),
        (1023, "AA"),
        (1, "AC"),
        (256, "CC"),
        (1024, ".."),
        (256, "BB"),
    ];
    let matrix: Vec<&str> = bands
        .iter()
        .flat_map(|&(n, row)| std::iter::repeat_n(row, n))
        .collect();
    let measured = judged(&request, &matrix);
    let [ab, ac, bc] = &measured.pairs[..] else {
        panic!("three pairs");
    };
    assert_eq!(measured.quadratic, ab.quadratic_squared);
    assert!(ab.quadratic_squared > ac.quadratic_squared);
    assert!(ab.quadratic_squared > bc.quadratic_squared);
    // About 13.00 and 10.74 million million.
    let whole = |f: Fraction| f.numerator / f.denominator / 1_000_000_000_000;
    assert_eq!(whole(ab.quadratic_squared), 12);
    assert_eq!(whole(bc.quadratic_squared), 10);
}

#[test]
fn row_counts_that_cannot_beat_the_best_are_not_searched() {
    // Searching every shape of these would take minutes.
    for (units, matrix) in [(1, "A"), (2, "AA")] {
        let report = generate(&request(&[("a", units)], (1, MAX_UNITS)), Search::Auto);
        assert_eq!(text(&report), matrix);
    }
}
