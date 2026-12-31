//! Compaction against hand-derived fixtures, a committed report and an
//! exhaustive reference.

use std::path::PathBuf;
use std::process::{Command, Output};

use analog_pcell::Fraction;
use analog_pcell::{
    check, check_routes, compact, compact_routes, route, verify_compaction,
    verify_compaction_routes, CompactError, CompactReport, LayoutPlan, Orientation, Placement,
    Problem, Proves, RedrawReason, RouteCompaction, RouteOutcome, Routes, Sense, Term, TermKind,
};
use serde_json::{json, Value as Json};

fn directory(case: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/compact")
        .join(case)
}

fn json_of(case: &str, name: &str) -> Json {
    serde_json::from_str(&std::fs::read_to_string(directory(case).join(name)).unwrap()).unwrap()
}

struct Case {
    problem: Json,
    plan: Json,
    placement: Json,
}

impl Case {
    fn fixture(case: &str) -> Case {
        Case {
            problem: json_of(case, "problem.json"),
            plan: json_of(case, "plan.json"),
            placement: json_of(case, "placement.json"),
        }
    }

    fn typed(&self) -> (Problem, LayoutPlan, Placement) {
        (
            Problem::from_json(&self.problem.to_string()).unwrap(),
            LayoutPlan::from_json(&self.plan.to_string()).unwrap(),
            Placement::from_json(&self.placement.to_string()).unwrap(),
        )
    }

    fn compact(&self) -> Result<CompactReport, CompactError> {
        let (problem, plan, placement) = self.typed();
        compact(&problem, &plan, &placement)
    }

    fn verify(&self, report: &CompactReport) -> Result<(), String> {
        let (problem, plan, placement) = self.typed();
        verify_compaction(&problem, &plan, &placement, report)
    }

    /// Compacts, and requires a legal result with verified certificates.
    fn solved(&self) -> CompactReport {
        let report = self.compact().unwrap();
        let (problem, plan, _) = self.typed();
        assert!(check(&problem, &plan, &report.placement).unwrap().satisfied);
        self.verify(&report).unwrap();
        report
    }
}

fn size(report: &CompactReport) -> [i64; 2] {
    let r = report.bbox_after;
    [r.x1 - r.x0, r.y1 - r.y0]
}

fn origins(report: &CompactReport) -> Vec<(i64, i64)> {
    report.placement.blocks.iter().map(|b| (b.x, b.y)).collect()
}

fn run(case: &str) -> Output {
    run_with(case, &[])
}

fn run_with(case: &str, more: &[&std::ffi::OsStr]) -> Output {
    let path = |name: &str| directory(case).join(name);
    Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
        .arg("compact")
        .arg("--problem")
        .arg(path("problem.json"))
        .arg("--placement")
        .arg(path("placement.json"))
        .args(more)
        .output()
        .unwrap()
}

#[test]
fn a_padded_ota_reaches_its_hand_derived_size() {
    let report = Case::fixture("ota").solved();
    // Width: the input pair, 40 + 10 + 40. Height: tail, pair and load rows,
    // 20 + 10 + 30 + 10 + 30.
    assert_eq!(size(&report), [90, 100]);
    let before = report.bbox_before;
    assert_eq!([before.x1 - before.x0, before.y1 - before.y0], [110, 170]);
    let area = report.area_reduction_fraction;
    assert_eq!((area.numerator, area.denominator), (97, 187));
    assert_eq!((report.width.extent, report.height.extent), (90, 100));
    // 30 of tail net: 70 apart in the input pair's sources, now 30 and 10.
    assert_eq!(
        (report.wirelength_before, report.wirelength_after),
        (194, 60)
    );

    // The loads have 10 of room about their ties; everything else is tight.
    // Symmetric partners each have the whole range, which they cannot take
    // independently: moving one moves the other.
    let slack: Vec<(&str, i64, i64)> = report
        .slack
        .iter()
        .map(|s| (s.id.as_str(), s.x, s.y))
        .collect();
    assert_eq!(
        slack,
        [
            ("in_l", 0, 0),
            ("in_r", 0, 0),
            ("load_l", 10, 0),
            ("load_r", 10, 0),
            ("tail", 0, 0)
        ]
    );
    assert_eq!((report.slack_count, report.max_slack_entries), (5, 64));
}

#[test]
fn a_tight_placement_keeps_its_dimensions() {
    let case = Case::fixture("asb");
    let report = case.solved();
    assert_eq!(report.bbox_after, report.bbox_before);
    assert_eq!(report.placement, case.typed().2);
    assert_eq!(report.area_reduction_fraction.numerator, 0);

    // Compacting a result changes nothing.
    let mut again = Case::fixture("ota");
    let first = again.solved();
    again.placement = serde_json::to_value(&first.placement).unwrap();
    let second = again.solved();
    assert_eq!(second.placement, first.placement);
    assert_eq!(second.bbox_after, second.bbox_before);
}

/// The sum a proof would give from clearances alone, without block spans.
fn clearances_only(report: &CompactReport) -> i128 {
    report.width.cases[0]
        .terms
        .iter()
        .filter(|t| t.kind == TermKind::Clearance)
        .map(|t| i128::from(t.gap.unwrap()) * t.coefficient.numerator)
        .sum()
}

#[test]
fn symmetry_holds_a_width_that_no_chain_of_clearances_does() {
    let report = Case::fixture("asb").solved();
    // `s`-`b` need no clearance, yet their gap stays 20.
    assert_eq!(report.width.extent, 70);
    assert_eq!(report.width.case_count, 1);
    let case = &report.width.cases[0];
    let terms: Vec<(TermKind, Vec<&str>, i64, i128)> = case
        .terms
        .iter()
        .map(|t| {
            let blocks = t.blocks.iter().map(String::as_str).collect();
            (t.kind, blocks, t.minimum, t.coefficient.numerator)
        })
        .collect();
    assert_eq!(
        terms,
        [
            (TermKind::BlockLow, vec!["a"], 0, 1),
            (TermKind::BlockHigh, vec!["b"], 10, 1),
            (TermKind::Clearance, vec!["a", "s"], 30, 2),
            (TermKind::SymmetryPair, vec!["a", "b"], -10, 1),
            (TermKind::SymmetrySelf, vec!["s"], 10, 1),
        ]
    );
    // 0 + 10 + 2 * 30 - 10 + 10.
    assert_eq!((case.bound.numerator, case.bound.denominator), (70, 1));
    assert_eq!(clearances_only(&report), 40);
}

#[test]
fn parity_needs_a_case_split_and_the_split_is_verified() {
    let case = Case::fixture("parity");
    let report = case.solved();
    // Rounding the relaxation's 10 + 4 + 10 = 24 up is not enough: the gap
    // of the pair about the 11 wide tail has to be odd.
    assert_eq!(size(&report), [25, 24]);
    assert_eq!(report.width.case_count, 3);
    assert!(report.width.cases.iter().any(|c| c.proves == Proves::Empty));

    let mut missing = report.clone();
    missing.width.cases.pop();
    missing.width.case_count -= 1;
    assert!(case.verify(&missing).unwrap_err().contains("cover"));
}

#[test]
fn a_distant_keep_out_does_not_change_the_search_or_the_size() {
    // With anything fixed in the plane, the placement is free to slide up to
    // the coordinate limit; branching must not follow it there.
    let mut case = Case::fixture("parity");
    case.problem["keep_outs"] =
        json!([{"id": "far", "rect": {"x0": 1000, "y0": 1000, "x1": 1001, "y1": 1001}}]);
    let report = case.solved();
    assert_eq!(size(&report), [25, 24]);
    // The box stays where the input's was.
    assert_eq!((report.bbox_after.x0, report.bbox_after.y0), (0, 0));
}

#[test]
fn the_verifier_rejects_a_certificate_that_does_not_prove_its_extent() {
    let case = Case::fixture("asb");
    let report = case.solved();
    let broken = |change: &dyn Fn(&mut CompactReport)| {
        let mut r = report.clone();
        change(&mut r);
        case.verify(&r).unwrap_err()
    };
    broken(&|r| r.width.extent = 71);
    broken(&|r| r.width.cases[0].bound.numerator = 71);
    broken(&|r| r.width.cases[0].terms[2].coefficient.numerator = 1);
    broken(&|r| r.width.cases[0].terms[2].minimum = 31);
    broken(&|r| r.width.cases[0].terms[2].gap = Some(21));
    broken(&|r| r.width.cases[0].terms[2].blocks.reverse());
    broken(&|r| {
        r.width.cases[0].terms.remove(0);
        r.width.cases[0].term_count -= 1;
    });
    assert!(broken(&|r| r.width.truncated = true).contains("truncated"));
    broken(&|r| r.placement.blocks[2].x += 1);
}

/// A small deterministic generator for the exhaustive test.
struct Random(u64);

impl Random {
    fn below(&mut self, n: i64) -> i64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((self.0 >> 33) % n as u64) as i64
    }

    fn one_in(&mut self, n: i64) -> bool {
        self.below(n) == 0
    }
}

const IDS: [&str; 4] = ["a", "b", "s", "c"];

/// A pair, a centred block and a free block on a grid small enough to
/// enumerate, written for a vertical axis and transposed for a horizontal one.
struct Small {
    horizontal: bool,
    /// Width and height as though the axis were vertical.
    sizes: [[i64; 2]; 4],
    /// Low corners, likewise.
    low: [[i64; 2]; 4],
    spacing: i64,
    a_s: i64,
    proximity: Option<i64>,
    alignment: Option<&'static str>,
    keep_out: Option<[i64; 4]>,
    outline: bool,
    nets: bool,
}

impl Small {
    fn random(r: &mut Random) -> Small {
        let pair = [1 + r.below(3), 1 + r.below(3)];
        let sizes = [
            pair,
            pair,
            [1 + r.below(3), 1 + r.below(3)],
            [1 + r.below(3), 1 + r.below(3)],
        ];
        let a = [r.below(4), r.below(6)];
        let s = [a[0] + pair[0] + r.below(4), r.below(6)];
        // b mirrors a about s's centre.
        let b = [2 * s[0] + sizes[2][0] - a[0] - pair[0], a[1]];
        let c = [r.below(12), r.below(10)];
        Small {
            horizontal: r.one_in(2),
            sizes,
            low: [a, b, s, c],
            spacing: r.below(3),
            a_s: r.below(4),
            proximity: r.one_in(3).then(|| 1 + r.below(5)),
            alignment: r.one_in(3).then(|| {
                ["left", "right", "top", "bottom", "center_x", "center_y"][r.below(6) as usize]
            }),
            keep_out: r.one_in(4).then(|| {
                let (x, y) = (r.below(12), r.below(10));
                [x, y, x + 1 + r.below(2), y + 1 + r.below(2)]
            }),
            outline: r.one_in(5),
            nets: r.one_in(2),
        }
    }

    fn turn(&self, v: [i64; 2]) -> [i64; 2] {
        if self.horizontal {
            [v[1], v[0]]
        } else {
            v
        }
    }

    fn size(&self, i: usize) -> [i64; 2] {
        self.turn(self.sizes[i])
    }

    fn placement(&self, low: &[[i64; 2]; 4]) -> Json {
        let axis = if self.horizontal { 1 } else { 0 };
        let blocks: Vec<Json> = (0..4)
            .map(|i| json!({"id": IDS[i], "x": low[i][0], "y": low[i][1]}))
            .collect();
        let mut blocks = blocks;
        // The mirror of a block whose box starts at its origin starts at
        // minus its size.
        blocks[1]["orientation"] = json!(if self.horizontal {
            "mirror_y"
        } else {
            "mirror_x"
        });
        let key = if self.horizontal { "y" } else { "x" };
        blocks[1][key] = json!(low[1][axis] + self.size(1)[axis]);
        json!({"schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": blocks,
            "axes": [{"id": "v", "twice_position": 2 * low[2][axis] + self.size(2)[axis]}]})
    }

    fn case(&self) -> Case {
        let blocks: Vec<Json> = (0..4)
            .map(|i| {
                let [w, h] = self.size(i);
                json!({"id": IDS[i], "bbox": {"x0": 0, "y0": 0, "x1": w, "y1": h},
                    "pins": [{"name": "p", "x": 0, "y": 0}, {"name": "q", "x": w, "y": h}]})
            })
            .collect();
        let mut problem = json!({"schema": "analog-pcell.problem/1", "dbu_nm": 1,
            "layout_plan": "plan.json", "blocks": blocks, "min_spacing": self.spacing,
            "spacings": [{"a": "a", "b": "s", "min": self.a_s}],
            "symmetry_axes": [{"id": "v",
                "axis": if self.horizontal { "horizontal" } else { "vertical" },
                "pairs": [{"a": "a", "b": "b"}], "self_symmetric": ["s"]}]});
        if let Some(max_gap) = self.proximity {
            problem["proximity_groups"] =
                json!([{"id": "near", "blocks": ["s", "c"], "max_gap": max_gap}]);
        }
        if let Some(edge) = self.alignment {
            problem["alignments"] = json!([{"id": "line", "edge": edge, "blocks": ["c", "s"]}]);
        }
        if let Some([x0, y0, x1, y1]) = self.keep_out {
            problem["keep_outs"] =
                json!([{"id": "k", "rect": {"x0": x0, "y0": y0, "x1": x1, "y1": y1}}]);
        }
        if self.outline {
            problem["outline"] = json!({"x0": -6, "y0": -6, "x1": 18, "y1": 18});
        }
        if self.nets {
            problem["nets"] = json!([
                {"name": "m", "pins": [{"block": "a", "pin": "q"}, {"block": "c", "pin": "p"}]},
                {"name": "n", "pins": [{"block": "s", "pin": "p"}, {"block": "c", "pin": "q"}]}]);
        }
        let mut low = self.low;
        for l in &mut low {
            *l = self.turn(*l);
        }
        Case {
            problem,
            plan: json!({"device_groups": IDS.map(|id| json!({"id": id}))}),
            placement: self.placement(&low),
        }
    }
}

/// The documented rule: whether boxes `i` and `j` are held apart on axis `k`,
/// and then whether `i` is the lower.
fn held(a: [i64; 4], b: [i64; 4], gap: i64, k: usize) -> Option<bool> {
    let spare = |k: usize| (b[k] - a[k + 2]).max(a[k] - b[k + 2]) - gap;
    (usize::from(spare(1) > spare(0)) == k).then(|| b[k] - a[k + 2] >= gap)
}

/// Every legal placement of the same topology that differs from the input on
/// axis `k` alone, as block low edges on that axis.
fn legal(small: &Small, problem: &Problem, plan: &LayoutPlan, k: usize) -> Vec<[i64; 4]> {
    let input: [[i64; 2]; 4] = small.low.map(|l| small.turn(l));
    let boxed = |low: [i64; 2], i: usize| {
        let [w, h] = small.size(i);
        [low[0], low[1], low[0] + w, low[1] + h]
    };
    let gap = |i: usize, j: usize| {
        if (i, j) == (0, 2) {
            small.a_s
        } else {
            small.spacing
        }
    };
    let across = usize::from(small.horizontal) == k;
    let range = -7..19;
    let mut out = Vec::new();
    for a in range.clone() {
        for s in range.clone() {
            // Across the axis b mirrors a about s; along it b is level with a.
            let b = if across {
                2 * s + small.size(2)[k] - a - small.size(0)[k]
            } else {
                a
            };
            for c in range.clone() {
                let mut low = input;
                for (i, v) in [a, b, s, c].into_iter().enumerate() {
                    low[i][k] = v;
                }
                let keeps = |i: usize, j_box: [i64; 4], j_new: [i64; 4], g: i64| {
                    held(boxed(input[i], i), j_box, g, k).is_none_or(|below| {
                        let new = boxed(low[i], i);
                        if below {
                            j_new[k] - new[k + 2] >= g
                        } else {
                            new[k] - j_new[k + 2] >= g
                        }
                    })
                };
                let pairs = (0..4).all(|i| {
                    (i + 1..4).all(|j| keeps(i, boxed(input[j], j), boxed(low[j], j), gap(i, j)))
                });
                let outs = small
                    .keep_out
                    .is_none_or(|r| (0..4).all(|i| keeps(i, r, r, 0)));
                if !(pairs && outs) {
                    continue;
                }
                let placement = Placement::from_json(&small.placement(&low).to_string()).unwrap();
                if check(problem, plan, &placement).unwrap().satisfied {
                    out.push([a, b, s, c]);
                }
            }
        }
    }
    out
}

#[test]
fn width_wirelength_ties_and_slack_match_exhaustive_enumeration() {
    let mut r = Random(7);
    let (mut cases, mut shrunk, mut with_nets, mut zero, mut positive) = (0, 0, 0, 0, 0);
    while cases < 70 {
        let small = Small::random(&mut r);
        let case = small.case();
        let (problem, plan, placement) = case.typed();
        if !check(&problem, &plan, &placement).unwrap().satisfied {
            continue;
        }
        cases += 1;
        with_nets += usize::from(small.nets);
        let report = case.solved();
        shrunk += usize::from(report.bbox_after != report.bbox_before);
        let got: Vec<[i64; 2]> = (0..4)
            .map(|i| {
                let b = &report.placement.blocks[i];
                let mut low = [b.x, b.y];
                if i == 1 {
                    let axis = usize::from(small.horizontal);
                    low[axis] -= small.size(1)[axis];
                }
                low
            })
            .collect();
        let mut wirelength = 0;
        for k in 0..2 {
            let w = |i: usize| small.size(i)[k];
            let extent = |p: &[i64; 4]| {
                let low = *p.iter().min().unwrap();
                (low, (0..4).map(|i| p[i] + w(i)).max().unwrap() - low)
            };
            // Pin `p` is at a block's low corner and `q` at its high one,
            // except that b, mirrored, is on no net.
            let length = |p: &[i64; 4]| {
                if small.nets {
                    (p[0] + w(0) - p[3]).abs() + (p[2] - p[3] - w(3)).abs()
                } else {
                    0
                }
            };
            let all = legal(&small, &problem, &plan, k);
            let least = all.iter().map(|p| extent(p).1).min().unwrap();
            let stated = [&report.width, &report.height][k].extent;
            assert_eq!(stated, least, "case {cases} axis {k}: {}", case.problem);
            let tight: Vec<_> = all.iter().filter(|p| extent(p).1 == least).collect();
            let shortest = tight.iter().map(|p| length(p)).min().unwrap();
            wirelength += shortest;

            // Held at the input's low edge, or as near as may be.
            let from = small
                .low
                .map(|l| small.turn(l)[k])
                .into_iter()
                .min()
                .unwrap();
            let pinned = small.keep_out.is_some() || small.outline;
            let anchor = if pinned {
                tight
                    .iter()
                    .filter(|p| length(p) == shortest)
                    .map(|p| extent(p).0)
                    .min_by_key(|&l| ((l - from).abs(), l))
                    .unwrap()
            } else {
                from
            };
            let held: Vec<_> = tight.iter().filter(|p| extent(p).0 == anchor).collect();
            let first = held
                .iter()
                .filter(|p| length(p) == shortest)
                .min_by_key(|p| ***p)
                .unwrap();
            let ours: Vec<i64> = got.iter().map(|l| l[k]).collect();
            assert_eq!(
                ours,
                first.to_vec(),
                "case {cases} axis {k}: {}",
                case.problem
            );
            for i in 0..4 {
                let ends = held.iter().map(|p| p[i]);
                let slack = ends.clone().max().unwrap() - ends.min().unwrap();
                let stated = [report.slack[i].x, report.slack[i].y][k];
                assert_eq!(
                    stated, slack,
                    "case {cases} axis {k} block {i}: {}",
                    case.problem
                );
                zero += usize::from(slack == 0);
                positive += usize::from(slack > 0);
            }
        }
        assert_eq!(report.wirelength_after, wirelength, "{}", case.problem);
    }
    assert!(shrunk > 30 && with_nets > 20 && zero > 0 && positive > 0);
}

#[test]
fn wirelength_ties_take_the_least_coordinate_of_each_block_in_turn() {
    let mut case = Case::fixture("nets");
    let report = case.solved();
    assert_eq!(size(&report), [10, 4]);
    assert_eq!((report.wirelength_before, report.wirelength_after), (12, 4));
    assert_eq!(origins(&report), [(0, 0), (10, 0), (4, 2)]);
    assert_eq!((report.slack[2].x, report.slack[2].y), (0, 2));

    // With b's pin low and a's high, every y of s is as short.
    case.problem["blocks"][1]["pins"][0]["y"] = json!(1);
    assert_eq!(origins(&case.solved())[2], (4, 0));
}

#[test]
fn the_report_matches_the_committed_file() {
    let output = run("ota");
    assert_eq!(output.status.code(), Some(0));
    let expected = std::fs::read_to_string(directory("ota").join("report.json")).unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
}

#[test]
fn an_illegal_or_uncheckable_input_gives_a_typed_error_and_no_placement() {
    let mut case = Case::fixture("asb");
    case.placement["blocks"][1]["x"] = json!(5);
    let Err(CompactError::Violations(report)) = case.compact() else {
        panic!("expected violations");
    };
    assert!(!report.satisfied);

    case.placement["blocks"].as_array_mut().unwrap().pop();
    assert!(matches!(case.compact(), Err(CompactError::Input(_))));

    // The command line: violations exit 1 with the checker's report.
    let dir = std::env::temp_dir().join(format!("analog-pcell-compact-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut broken = Case::fixture("asb");
    broken.placement["blocks"][1]["x"] = json!(5);
    for (name, value) in [
        ("problem.json", &broken.problem),
        ("plan.json", &broken.plan),
        ("placement.json", &broken.placement),
    ] {
        std::fs::write(dir.join(name), value.to_string()).unwrap();
    }
    let output = run(dir.to_str().unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(output.status.code(), Some(1));
    let printed: Json = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["schema"], "analog-pcell.check/1");
}

impl Case {
    fn routes(&self, routes: &Json) -> Routes {
        Routes::from_json(&routes.to_string()).unwrap()
    }

    fn compact_routes(&self, routes: &Json) -> Result<CompactReport, CompactError> {
        let (problem, plan, placement) = self.typed();
        compact_routes(&problem, &plan, &placement, &self.routes(routes))
    }

    fn verify_routes(&self, routes: &Json, report: &CompactReport) -> Result<(), String> {
        let (problem, plan, placement) = self.typed();
        verify_compaction_routes(&problem, &plan, &placement, &self.routes(routes), report)
    }
}

/// The `channel` fixture: a mirrored pair `a`, `b` with a straight wire `w`
/// between them, from `u` below to `t` above, and a mirrored pair of routed
/// nets from `a` and `b` to `t`.
fn channel() -> (Case, Json) {
    (Case::fixture("channel"), json_of("channel", "routes.json"))
}

fn compacted(report: &CompactReport) -> (&Routes, &[analog_pcell::RoutePair]) {
    match report.routes.as_ref().unwrap() {
        RouteCompaction::Compacted { routes, pairs, .. } => (routes, pairs),
        other => panic!("{other:?}"),
    }
}

#[test]
fn routes_are_stretched_to_a_hand_derived_box_that_a_wire_holds_open() {
    let (case, routes) = channel();
    let report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();

    // Width: a, spacing 3, the wire of 4, spacing 3, b. Height: u, 2, a, the
    // half via, spacing 3 to the half pin of w under t, and t.
    assert_eq!(size(&report), [30, 4 + 2 + 10 + (1 + 3 + 2) + 4]);
    let before = report.bbox_before;
    assert_eq!([before.x1 - before.x0, before.y1 - before.y0], [60, 74]);

    let (problem, plan, _) = case.typed();
    let (out, pairs) = compacted(&report);
    assert!(check(&problem, &plan, &report.placement).unwrap().satisfied);
    let judged = check_routes(&problem, &plan, &report.placement, out).unwrap();
    assert_eq!((judged.satisfied, judged.defect_count), (true, 0));
    let names: Vec<&str> = out.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["dl", "dr", "w"]);
    assert!(pairs.iter().all(|p| p.mirrored_before && p.mirrored_after));

    // Blocks alone would be 22 wide: the wire holds the other 8.
    let blocks = case.solved();
    assert_eq!(size(&blocks), [22, 22]);
    assert!(blocks.routes.is_none());
    let holding: Vec<_> = report.width.cases[0]
        .terms
        .iter()
        .filter(|t| t.kind == TermKind::RouteClearance)
        .map(|t| (t.shapes.clone(), t.gap, t.minimum, t.coefficient.numerator))
        .collect();
    let shapes = vec!["blocks[0]".to_owned(), "nets[2].segments[0]".to_owned()];
    assert_eq!(holding, [(shapes, Some(3), 12, 2)]);
    // And a via holds the height.
    assert!(report.height.cases[0].terms.iter().any(|t| {
        t.kind == TermKind::RouteClearance && t.shapes[0] == "nets[1].vias[0]"
            || t.kind == TermKind::RouteClearance && t.shapes[0] == "nets[0].vias[0]"
    }));
}

#[test]
fn the_verifier_rejects_tampered_route_terms_and_routes() {
    let (case, routes) = channel();
    let report = case.compact_routes(&routes).unwrap();
    let at = report.width.cases[0]
        .terms
        .iter()
        .position(|t| t.kind == TermKind::RouteClearance)
        .unwrap();
    let broken = |change: &dyn Fn(&mut CompactReport)| {
        let mut r = report.clone();
        change(&mut r);
        case.verify_routes(&routes, &r).unwrap_err()
    };
    broken(&|r| r.width.cases[0].terms[at].minimum += 1);
    broken(&|r| r.width.cases[0].terms[at].gap = Some(4));
    broken(&|r| r.width.cases[0].terms[at].shapes.reverse());
    broken(&|r| r.width.cases[0].terms[at].shapes[1] = "nets[0].segments[0]".to_owned());
    broken(&|r| r.width.cases[0].terms[at].kind = TermKind::RouteContact);
    broken(&|r| r.width.cases[0].terms[at].coefficient.numerator = 1);

    fn returned(r: &mut CompactReport) -> &mut analog_pcell::Routes {
        match r.routes.as_mut().unwrap() {
            RouteCompaction::Compacted { routes, .. } => routes,
            other => panic!("{other:?}"),
        }
    }
    // Shorten the wire until it disconnects from its pin.
    let error = broken(&|r| returned(r).nets[2].segments[0].y1 -= 10);
    assert_eq!(error, "the returned routes break routing rules");
    broken(&|r| returned(r).nets[2].segments[0].y1 += 1);
    broken(&|r| returned(r).nets[0].segments[0].x0 += 1);
    broken(&|r| returned(r).nets[0].vias.clear());
    broken(&|r| {
        returned(r).nets.pop();
    });
    broken(&|r| r.routes = None);
    // The blocks-only verifier does not take a report with routes.
    assert!(case.verify(&report).unwrap_err().contains("routes"));
}

#[test]
fn routes_that_cannot_keep_their_shape_must_be_redrawn() {
    let (mut case, mut routes) = channel();
    // With no spacing on m2, two nets' wires may meet at a corner, which no
    // single axis keeps apart.
    case.problem["routing"]["layers"][1]["spacing"] = json!(0);
    let stubs = [(0, 5, 15, 50), (1, 15, 55, 54)];
    for (net, x0, x1, y) in stubs {
        routes["nets"][net]["segments"]
            .as_array_mut()
            .unwrap()
            .push(json!({"layer": "m2", "x0": x0, "y0": y, "x1": x1, "y1": y}));
    }
    let report = case.compact_routes(&routes).unwrap();
    assert_eq!(
        report.routes,
        Some(RouteCompaction::Redraw {
            reason: RedrawReason::CornerContact
        })
    );
    // The rest is the blocks-only result.
    let mut blocks = report.clone();
    blocks.routes = None;
    assert_eq!(blocks, case.compact().unwrap());
    case.verify_routes(&routes, &report).unwrap();
}

#[test]
fn input_routes_with_defects_or_without_sense_give_no_placement() {
    let (case, mut routes) = channel();
    routes["nets"][2]["segments"][0]["y1"] = json!(60);
    let Err(CompactError::RouteViolations(report)) = case.compact_routes(&routes) else {
        panic!("expected route violations");
    };
    assert!(!report.satisfied);

    routes["nets"][2]["name"] = json!("nothing");
    assert!(matches!(
        case.compact_routes(&routes),
        Err(CompactError::Input(_))
    ));
}

#[test]
fn an_unmirrored_pair_is_reported_as_such() {
    let (case, mut routes) = channel();
    routes["nets"][1]["segments"]
        .as_array_mut()
        .unwrap()
        .push(json!({"layer": "m2", "x0": 55, "y0": 50, "x1": 65, "y1": 50}));
    let report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    let pair = &compacted(&report).1[0];
    assert_eq!((pair.mirrored_before, pair.mirrored_after), (false, false));

    let mut claimed = report.clone();
    if let Some(RouteCompaction::Compacted { pairs, .. }) = claimed.routes.as_mut() {
        pairs[0].mirrored_after = true;
    }
    assert!(case.verify_routes(&routes, &claimed).is_err());
}

#[test]
fn varied_routed_placements_compact_and_verify() {
    let mut r = Random(11);
    let (mut solved, mut redrawn) = (0, 0);
    for _ in 0..600 {
        let (mut case, mut routes) = channel();
        for layer in 0..2 {
            let layer = &mut case.problem["routing"]["layers"][layer];
            layer["width"] = json!(2 + r.below(4));
            layer["spacing"] = json!(r.below(4));
        }
        case.problem["routing"]["grid"]["pitch"] = json!(16);
        case.problem["min_spacing"] = json!(r.below(4));
        case.problem["routing"]["via"]["size"] = json!(1 + r.below(2));
        if r.one_in(4) {
            let (x, y) = (r.below(90) - 20, r.below(110) - 20);
            case.problem["keep_outs"] = json!([{"id": "k",
                "rect": {"x0": x, "y0": y, "x1": x + 3, "y1": y + 3}}]);
        }
        // Move the pair out, t up, and u down, each with its wires.
        let (out, up) = (r.below(12) - 4, r.below(20) - 10);
        let (a_up, stub) = (r.below(16) - 8, r.below(3));
        case.placement["blocks"][0]["x"] = json!(-out);
        case.placement["blocks"][1]["x"] = json!(60 + out);
        for b in [0, 1] {
            case.placement["blocks"][b]["y"] = json!(30 + a_up);
        }
        case.placement["blocks"][2]["y"] = json!(70 + up);
        for (net, x, inner) in [(0, 5 - out, 27), (1, 55 + out, 33)] {
            let via_y = 40 + a_up;
            let top = 72 + up;
            routes["nets"][net]["segments"] = json!([
                {"layer": "m2", "x0": x, "y0": via_y, "x1": x, "y1": top},
                {"layer": "m2", "x0": x.min(inner), "y0": top, "x1": x.max(inner), "y1": top}]);
            routes["nets"][net]["vias"] = json!([{"x": x, "y": via_y, "count": 1 + r.below(2)}]);
        }
        routes["nets"][2]["segments"][0]["y1"] = json!(70 + up);
        if stub > 0 {
            let y = 50 + r.below(10);
            routes["nets"][0]["segments"].as_array_mut().unwrap().push(
                json!({"layer": "m2", "x0": 5 - out, "y0": y, "x1": 9 - out + r.below(8), "y1": y}),
            );
        }
        match case.compact_routes(&routes) {
            Ok(report) => {
                case.verify_routes(&routes, &report)
                    .unwrap_or_else(|e| panic!("{e}\n{}\n{}", case.problem, routes));
                match report.routes.as_ref().unwrap() {
                    RouteCompaction::Redraw { reason } => {
                        assert_eq!(*reason, RedrawReason::CornerContact, "{}", case.problem);
                        redrawn += 1;
                    }
                    RouteCompaction::Compacted { routes: out, .. } => {
                        solved += 1;
                        let before = report.bbox_before;
                        let [w, h] = size(&report);
                        assert!(w <= before.x1 - before.x0 && h <= before.y1 - before.y0);
                        // The result is itself a legal input of the same size
                        // or less.
                        let mut again = Case::fixture("channel");
                        again.problem = case.problem.clone();
                        again.placement = serde_json::to_value(&report.placement).unwrap();
                        let out = serde_json::to_value(out).unwrap();
                        let second = again.compact_routes(&out).unwrap();
                        assert!(size(&second)[0] <= w && size(&second)[1] <= h);
                    }
                }
            }
            Err(CompactError::Violations(_) | CompactError::RouteViolations(_)) => {}
            Err(e) => panic!("{e}: {}\n{routes}", case.problem),
        }
    }
    assert!(solved > 100, "{solved} {redrawn}");
}

/// Swaps x and y throughout a case and its routes.
fn transposed(value: &Json) -> Json {
    match value {
        Json::Object(map) => map
            .iter()
            .map(|(key, v)| {
                let key = match key.as_str() {
                    "x" => "y",
                    "y" => "x",
                    "x0" => "y0",
                    "y0" => "x0",
                    "x1" => "y1",
                    "y1" => "x1",
                    other => other,
                };
                (key.to_owned(), transposed(v))
            })
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Json::Array(all) => all.iter().map(transposed).collect(),
        Json::String(s) if s == "vertical" => json!("horizontal"),
        Json::String(s) if s == "mirror_x" => json!("mirror_y"),
        other => other.clone(),
    }
}

#[test]
fn a_horizontal_axis_gives_the_transposed_box() {
    let (mut case, routes) = channel();
    case.problem = transposed(&case.problem);
    case.placement = transposed(&case.placement);
    let routes = transposed(&routes);
    let report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    assert_eq!(size(&report), [26, 30]);
    let pair = &compacted(&report).1[0];
    assert!(pair.mirrored_before && pair.mirrored_after);
}

#[test]
fn the_routers_own_routes_compact_and_verify() {
    for directory in ["route", "route/resistance"] {
        let fixtures = format!("../{directory}");
        let problem = json_of(&fixtures, "problem.json");
        let case = Case {
            plan: json_of(&fixtures, problem["layout_plan"].as_str().unwrap()),
            placement: json_of(&fixtures, "placement.json"),
            problem,
        };
        let (problem, plan, placement) = case.typed();
        let routed = route(&problem, &plan, &placement).unwrap();
        let RouteOutcome::Routed { routes, .. } = routed.outcome else {
            panic!("{directory} does not route");
        };
        let routes = serde_json::to_value(routes).unwrap();
        let report = case.compact_routes(&routes).unwrap();
        case.verify_routes(&routes, &report).unwrap();
        let (_, pairs) = compacted(&report);
        assert!(pairs.iter().all(|p| p.mirrored_before && p.mirrored_after));
        let before = report.bbox_before;
        let [w, h] = size(&report);
        assert!(w * h < (before.x1 - before.x0) * (before.y1 - before.y0));
    }
}

#[test]
fn the_routed_report_matches_the_committed_file() {
    let routes = directory("channel").join("routes.json");
    let output = run_with("channel", &["--routes".as_ref(), routes.as_os_str()]);
    assert_eq!(output.status.code(), Some(0));
    let expected = std::fs::read_to_string(directory("channel").join("report.json")).unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
}

/// Blocks `a` and `b`, 6 apart in height, each with two pins that one wire of
/// its own net touches from below their centres. The two wires mirror.
fn mirrored_wires() -> (Case, Json) {
    let block = |id: &str, y: i64| {
        json!({
            "id": id,
            "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10},
            "pins": [
                {"name": "q", "x": 2, "y": y, "layer": "m2"},
                {"name": "r", "x": 8, "y": y, "layer": "m2"}
            ],
            "obstructs": []
        })
    };
    let (mut case, _) = channel();
    let mut routing = case.problem["routing"].clone();
    routing["layers"][1]["width"] = json!(4);
    routing["pairs"] = json!([{"a": "p", "b": "n", "axis": "v"}]);
    let net = |name: &str, id: &str| json!({"name": name, "pins": [{"block": id, "pin": "q"}, {"block": id, "pin": "r"}]});
    case.problem = json!({
        "schema": "analog-pcell.problem/1",
        "dbu_nm": 1,
        "layout_plan": "plan.json",
        "blocks": [block("a", 8), block("b", 2), {
            "id": "t", "bbox": {"x0": 0, "y0": 0, "x1": 6, "y1": 4},
            "pins": [], "obstructs": []
        }],
        "min_spacing": 2,
        "symmetry_axes": [{"id": "v", "axis": "vertical", "self_symmetric": ["t"]}],
        "nets": [net("p", "a"), net("n", "b")],
        "routing": routing
    });
    case.plan = json!({"device_groups": [{"id": "a"}, {"id": "b"}, {"id": "t"}]});
    case.placement = json!({
        "schema": "analog-pcell.placement/1",
        "dbu_nm": 1,
        "blocks": [
            {"id": "a", "x": 0, "y": 0},
            {"id": "b", "x": 20, "y": 6},
            {"id": "t", "x": 12, "y": 0}
        ],
        "axes": [{"id": "v", "twice_position": 30}]
    });
    let wire = |name: &str, x0: i64| {
        json!({"name": name, "vias": [], "segments":
            [{"layer": "m2", "x0": x0, "y0": 6, "x1": x0 + 6, "y1": 6}]})
    };
    let routes = json!({
        "schema": "analog-pcell.routes/1",
        "dbu_nm": 1,
        "nets": [wire("p", 2), wire("n", 22)]
    });
    (case, routes)
}

#[test]
fn a_mirror_term_cannot_tie_pins_that_happen_to_mirror() {
    let (case, routes) = mirrored_wires();
    let report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    assert_eq!(report.height.extent, 10);

    // A legal 16-unit result, "proved" by holding the two pins level.
    let mut forged = report.clone();
    forged.placement.blocks[1].y = forged.placement.blocks[0].y + 6;
    forged.bbox_after.y1 = forged.bbox_after.y0 + 16;
    let area = |r: analog_pcell::Rect| (r.x1 - r.x0) * (r.y1 - r.y0);
    let (before, after) = (area(forged.bbox_before), area(forged.bbox_after));
    forged.area_reduction_fraction.numerator = i128::from(before - after);
    forged.area_reduction_fraction.denominator = i128::from(before);
    let term = |kind, blocks: &[&str], minimum| Term {
        kind,
        constraint: None,
        blocks: blocks.iter().map(|&b| b.to_owned()).collect(),
        shapes: Vec::new(),
        sense: None,
        side: None,
        gap: None,
        minimum,
        coefficient: Fraction {
            numerator: 1,
            denominator: 1,
        },
    };
    let mut level = term(TermKind::RouteMirror, &[], 6);
    level.constraint = Some("v".to_owned());
    level.shapes = vec!["pins[0][0]".to_owned(), "pins[1][1]".to_owned()];
    level.sense = Some(Sense::AtLeast);
    forged.height.extent = 16;
    forged.height.case_count = 1;
    forged.height.cases.truncate(1);
    let proof = &mut forged.height.cases[0];
    proof.splits.clear();
    proof.proves = Proves::Extent;
    proof.bound.numerator = 16;
    proof.bound.denominator = 1;
    proof.term_count = 3;
    proof.terms = vec![
        term(TermKind::BlockLow, &["a"], 0),
        level,
        term(TermKind::BlockHigh, &["b"], 10),
    ];
    let error = case.verify_routes(&routes, &forged).unwrap_err();
    assert!(error.contains("does not follow"), "{error}");
}

#[test]
fn the_verifier_rejects_a_wire_that_lost_its_contact_or_changed_sides() {
    // A stub touching a wire along its width, then moved away from it.
    let (case, mut routes) = channel();
    routes["nets"][0]["segments"]
        .as_array_mut()
        .unwrap()
        .push(json!({"layer": "m2", "x0": 6, "y0": 53, "x1": 12, "y1": 53}));
    let mut report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    let Some(RouteCompaction::Compacted { routes: out, .. }) = report.routes.as_mut() else {
        panic!("not compacted");
    };
    let stub = &mut out.nets[0].segments[2];
    (stub.x0, stub.x1, stub.y0, stub.y1) = (1, 2, 6, 6);
    let error = case.verify_routes(&routes, &report).unwrap_err();
    assert!(error.contains("contact"), "{error}");

    // Wires under a keep-out, moved over it while they still touch their pins.
    let (mut case, routes) = mirrored_wires();
    case.problem["blocks"].as_array_mut().unwrap().truncate(1);
    case.problem["blocks"][0]["pins"][0]["y"] = json!(10);
    case.problem["blocks"][0]["pins"][1]["y"] = json!(10);
    case.problem["symmetry_axes"] = json!([]);
    case.problem["routing"]["pairs"] = json!([]);
    case.problem["nets"].as_array_mut().unwrap().pop();
    case.problem["keep_outs"] =
        json!([{"id": "k", "rect": {"x0": 4, "y0": 10, "x1": 6, "y1": 11}}]);
    case.plan = json!({"device_groups": [{"id": "a"}]});
    case.placement["blocks"].as_array_mut().unwrap().truncate(1);
    case.placement["axes"] = json!([]);
    let mut routes = routes;
    routes["nets"].as_array_mut().unwrap().pop();
    routes["nets"][0]["segments"][0]["y0"] = json!(8);
    routes["nets"][0]["segments"][0]["y1"] = json!(8);
    let mut report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    let Some(RouteCompaction::Compacted { routes: out, .. }) = report.routes.as_mut() else {
        panic!("not compacted");
    };
    (out.nets[0].segments[0].y0, out.nets[0].segments[0].y1) = (13, 13);
    let error = case.verify_routes(&routes, &report).unwrap_err();
    assert!(error.contains("changed sides"), "{error}");
}

#[test]
fn a_redraw_report_is_checked_against_the_input_routes() {
    let (case, mut routes) = channel();
    let mut report = case.solved();
    report.routes = Some(RouteCompaction::Redraw {
        reason: RedrawReason::CornerContact,
    });
    // These routes have no corner contact.
    assert!(case.verify_routes(&routes, &report).is_err());

    report.routes = Some(RouteCompaction::Redraw {
        reason: RedrawReason::CheckFailed,
    });
    case.verify_routes(&routes, &report).unwrap();
    routes["nets"][2]["name"] = json!("absent");
    assert!(case.verify_routes(&routes, &report).is_err());
}

#[test]
fn the_verifier_rejects_wrong_boxes_and_reduction() {
    let (case, routes) = channel();
    let report = case.compact_routes(&routes).unwrap();
    let mut shifted = report.clone();
    shifted.bbox_before.x1 += 10;
    shifted.bbox_after.x1 += 10;
    assert!(case.verify_routes(&routes, &shifted).is_err());
    let mut reduced = report.clone();
    reduced.area_reduction_fraction.numerator += 1;
    assert!(case.verify_routes(&routes, &reduced).is_err());
    let mut blocks = case.solved();
    blocks.bbox_before.y1 += 1;
    assert!(case.verify(&blocks).is_err());
}

#[test]
fn too_many_route_shapes_are_refused_before_the_route_check() {
    let (case, mut routes) = channel();
    // Far past the limit, and each one a defect the route check would report.
    routes["nets"][0]["vias"] = json!(vec![json!({"x": 90, "y": 90}); 300]);
    assert!(matches!(
        case.compact_routes(&routes),
        Err(CompactError::Input(_))
    ));
}

#[test]
fn the_verifier_rejects_a_flipped_block() {
    let (case, routes) = channel();
    let mut report = case.compact_routes(&routes).unwrap();
    // The same box, with the routed pin moved to the opposite edge.
    let block = report
        .placement
        .blocks
        .iter_mut()
        .find(|b| b.id == "u")
        .unwrap();
    assert_eq!((block.orientation, block.y), (Orientation::None, 0));
    (block.orientation, block.y) = (Orientation::MirrorY, 4);
    let Some(RouteCompaction::Compacted {
        routes: out, nets, ..
    }) = report.routes.as_mut()
    else {
        panic!("not compacted");
    };
    let (net, wire) = out
        .nets
        .iter_mut()
        .enumerate()
        .find(|(_, n)| n.name == "w")
        .unwrap();
    assert_eq!(wire.segments[0].y0, 4);
    wire.segments[0].y0 = 0;
    let length = nets[net]
        .length_after
        .iter_mut()
        .find(|l| l.layer == "m1")
        .unwrap();
    assert_eq!(length.length, 18);
    length.length = 22;
    let error = case.verify_routes(&routes, &report).unwrap_err();
    assert!(error.contains("orientation"), "{error}");
}

#[test]
fn a_mirrored_pair_keeps_each_via_with_its_image() {
    // Wider blocks, so that the pins hold each wire long.
    let (mut case, mut routes) = mirrored_wires();
    for block in 0..2 {
        case.problem["blocks"][block]["bbox"]["x1"] = json!(30);
        case.problem["blocks"][block]["pins"][1]["x"] = json!(28);
    }
    case.placement["blocks"][1]["x"] = json!(40);
    case.placement["blocks"][2]["x"] = json!(32);
    case.placement["axes"][0]["twice_position"] = json!(70);
    for (net, x0) in [(0, 2), (1, 42)] {
        routes["nets"][net]["segments"][0]["x0"] = json!(x0);
        routes["nets"][net]["segments"][0]["x1"] = json!(x0 + 26);
    }
    let via = |x: i64| json!({"x": x, "y": 6, "count": 1});
    routes["nets"][0]["vias"] = json!([via(12), via(18)]);
    routes["nets"][1]["vias"] = json!([via(58), via(52)]);
    let mut report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    let twice = report.placement.axes[0].twice_position;
    let Some(RouteCompaction::Compacted { routes: out, .. }) = report.routes.as_mut() else {
        panic!("not compacted");
    };
    // Two distinct places inside the wire, and their images in the same order.
    let wire = &out.nets[0].segments[0];
    let inside = [wire.x0 + 1, wire.x1 - 1];
    assert!(inside[0] < inside[1]);
    for (i, x) in inside.into_iter().enumerate() {
        out.nets[0].vias[i].x = x;
        out.nets[1].vias[i].x = twice - x;
    }
    case.verify_routes(&routes, &report).unwrap();
    let Some(RouteCompaction::Compacted { routes: out, .. }) = report.routes.as_mut() else {
        panic!("not compacted");
    };
    out.nets[1].vias.swap(0, 1);
    let error = case.verify_routes(&routes, &report).unwrap_err();
    assert!(error.contains("lost its mirror"), "{error}");
}

#[test]
fn the_verifier_rejects_fractions_whose_products_overflow() {
    let huge = Fraction {
        numerator: i128::MAX - 1,
        denominator: i128::MAX,
    };
    let (case, routes) = channel();
    let report = case.compact_routes(&routes).unwrap();
    let mut reduced = report.clone();
    reduced.area_reduction_fraction = huge;
    assert!(case.verify_routes(&routes, &reduced).is_err());

    // Halves written as 2/2 make both cross products of the bound overflow.
    let mut bounded = report;
    let proof = &mut bounded.width.cases[0];
    for term in &mut proof.terms {
        term.coefficient.numerator *= 2;
        term.coefficient.denominator *= 2;
    }
    case.verify_routes(&routes, &bounded).unwrap();
    bounded.width.cases[0].bound = huge;
    assert!(case.verify_routes(&routes, &bounded).is_err());
}

/// A tall block c left of a and b. Only a carries a wire, entirely inside its box.
fn routed_row() -> (Case, Json) {
    let block =
        |id, w, h| json!({"id": id, "bbox": {"x0": 0, "y0": 0, "x1": w, "y1": h}, "obstructs": []});
    let mut a = block("a", 10, 10);
    a["pins"] = json!([
        {"name": "p", "x": 2, "y": 5, "layer": "m1"},
        {"name": "q", "x": 8, "y": 5, "layer": "m1"}
    ]);
    let mut routing = json_of("channel", "problem.json")["routing"].clone();
    routing["pairs"] = json!([]);
    let case = Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": [block("c", 2, 30), a, block("b", 10, 10)],
            "min_spacing": 2, "nets": [{"name": "w", "pins": [
                {"block": "a", "pin": "p"}, {"block": "a", "pin": "q"}
            ]}], "routing": routing
        }),
        plan: json!({"device_groups": [{"id": "c"}, {"id": "a"}, {"id": "b"}]}),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [{"id": "c", "x": 0, "y": 0}, {"id": "a", "x": 10, "y": 0},
                       {"id": "b", "x": 40, "y": 0}]
        }),
    };
    let routes = json!({
        "schema": "analog-pcell.routes/1", "dbu_nm": 1,
        "nets": [{"name": "w", "segments": [{"layer": "m1", "x0": 12, "y0": 5, "x1": 18, "y1": 5}]}]
    });
    (case, routes)
}

fn shift_wire_x(report: &mut CompactReport, dx: i64) {
    let Some(RouteCompaction::Compacted { routes, .. }) = &mut report.routes else {
        panic!("expected compacted routes");
    };
    let wire = &mut routes.nets[0].segments[0];
    wire.x0 += dx;
    wire.x1 += dx;
}

#[test]
fn routed_blocks_keep_their_input_order_even_at_the_certified_width() {
    let (case, routes) = routed_row();
    let mut report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    assert_eq!(origins(&report), [(0, 0), (4, 0), (16, 0)]);
    assert_eq!(size(&report), [26, 30]);

    // Swap a and b, taking the wire with a. The extent and its proof still agree.
    report.placement.blocks[1].x = 16;
    report.placement.blocks[2].x = 4;
    shift_wire_x(&mut report, 12);
    assert!(case.verify_routes(&routes, &report).is_err());
}

#[test]
fn routed_blocks_keep_the_required_gap_on_the_selected_axis() {
    let (mut case, routes) = routed_row();
    case.problem["min_spacing"] = json!(0);
    case.problem["spacings"] = json!([{"a": "a", "b": "c", "min": 2},
                                      {"a": "b", "b": "a", "min": 2}]);
    let mut report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    assert_eq!(size(&report), [26, 30]);

    // Another axis can become the roomier one while the original side holds.
    report.placement.blocks[2].y = 16;
    case.verify_routes(&routes, &report).unwrap();

    // A vertical gap makes both placements legal. The first stacks b above a;
    // the second leaves only one of the two required units to the right of a.
    for (x, width, saved) in [(4, 14, (18, 25)), (15, 25, (1, 2))] {
        report.placement.blocks[2].x = x;
        report.placement.blocks[2].y = 12;
        report.bbox_after.x1 = width;
        report.width.extent = width;
        report.area_reduction_fraction = Fraction {
            numerator: saved.0,
            denominator: saved.1,
        };
        assert!(case.verify_routes(&routes, &report).is_err(), "b at x={x}");
    }
}

#[test]
fn a_routed_placement_keeps_the_side_of_a_keep_out_absent_from_its_proof() {
    let (mut case, routes) = routed_row();
    // The wire stays below k. The tall block c must stay to its right.
    case.problem["keep_outs"] =
        json!([{"id": "k", "rect": {"x0": -3, "y0": 28, "x1": -1, "y1": 30}}]);
    let mut report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    assert!(report
        .width
        .cases
        .iter()
        .chain(&report.height.cases)
        .flat_map(|c| &c.terms)
        .all(|t| t.kind != TermKind::KeepOut));
    for block in &mut report.placement.blocks {
        block.x -= 40;
    }
    shift_wire_x(&mut report, -40);
    report.bbox_after.x0 -= 40;
    report.bbox_after.x1 -= 40;
    assert!(case.verify_routes(&routes, &report).is_err());
}

#[test]
fn split_endpoints_at_the_integer_limits_are_checked_without_wrapping() {
    use analog_pcell::{CaseSplit, Variable};

    let (case, routes) = mirrored_wires();
    let mut report = case.compact_routes(&routes).unwrap();
    let proof = &mut report.width;
    assert_eq!(proof.case_count, 1);
    proof.cases.push(proof.cases[0].clone());
    proof.case_count = 2;
    for (leaf, sense) in proof.cases.iter_mut().zip([Sense::AtMost, Sense::AtLeast]) {
        leaf.splits.push(CaseSplit {
            variable: Variable::Route("nets[0].segments[0].end".into()),
            sense,
            value: 0,
            coefficient: Fraction {
                numerator: 0,
                denominator: 1,
            },
        });
    }
    // In either branch order, MAX and MIN are not adjacent.
    report.width.cases[0].splits[0].value = i64::MAX;
    report.width.cases[1].splits[0].value = i64::MIN;
    assert!(case.verify_routes(&routes, &report).is_err());
    report.width.cases.reverse();
    assert!(case.verify_routes(&routes, &report).is_err());

    // At both limits the adjacent splits cover every integer. With zero
    // weight they leave the original proof unchanged.
    for low in [i64::MAX - 1, i64::MIN] {
        report.width.cases[0].splits[0].value = low + 1;
        report.width.cases[1].splits[0].value = low;
        case.verify_routes(&routes, &report).unwrap();
    }

    // Taking the <= MIN inequality once adds 2^63 to the right-hand side.
    report.width.cases[1].splits[0].coefficient.numerator = 1;
    assert!(case.verify_routes(&routes, &report).is_err());
}

/// Block a carries a wire with a via on its pin; block b, above it, obstructs
/// the via's lower layer.
#[test]
fn a_via_exempt_at_a_pin_stays_on_it() {
    let mut a = json!({"id": "a", "bbox": {"x0": 0, "y0": 0, "x1": 12, "y1": 6},
                       "obstructs": []});
    a["pins"] = json!([
        {"name": "p", "x": 4, "y": 1, "layer": "m2"},
        {"name": "q", "x": 4, "y": 6, "layer": "m2"}
    ]);
    let b = json!({"id": "b", "bbox": {"x0": 0, "y0": 0, "x1": 10, "y1": 10},
                   "pins": [{"name": "o", "x": 4, "y": 0, "layer": "m1"}],
                   "obstructs": ["m1"]});
    let mut routing = json_of("channel", "problem.json")["routing"].clone();
    routing["pairs"] = json!([]);
    let case = Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": [a, b], "min_spacing": 0,
            "outline": {"x0": 0, "y0": 0, "x1": 12, "y1": 16},
            "nets": [{"name": "w", "pins": [
                {"block": "a", "pin": "p"}, {"block": "a", "pin": "q"}
            ]}],
            "routing": routing
        }),
        plan: json!({"device_groups": [{"id": "a"}, {"id": "b"}]}),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [{"id": "a", "x": 0, "y": 0}, {"id": "b", "x": 0, "y": 6}]
        }),
    };
    let routes = json!({
        "schema": "analog-pcell.routes/1", "dbu_nm": 1,
        "nets": [{"name": "w",
            "segments": [{"layer": "m2", "x0": 4, "y0": 1, "x1": 4, "y1": 6}],
            "vias": [{"x": 4, "y": 6, "count": 1}]}]
    });
    let report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    assert_eq!(report.slack[1].x, 0);

    // Away from the pin the via is inside the obstruction.
    let (problem, plan, _) = case.typed();
    let (out, _) = compacted(&report);
    for x in [1, 2] {
        let mut moved = report.placement.clone();
        moved.blocks[1].x = x;
        assert!(check(&problem, &plan, &moved).unwrap().satisfied);
        assert!(
            !check_routes(&problem, &plan, &moved, out)
                .unwrap()
                .satisfied
        );
        let mut forged = report.clone();
        forged.placement = moved;
        assert!(case.verify_routes(&routes, &forged).is_err());
    }
}

#[test]
fn a_wire_carried_by_a_block_stays_in_the_coordinate_range() {
    let m = analog_pcell::MAX_COORDINATE;
    let a = json!({"id": "a", "bbox": {"x0": 0, "y0": 0, "x1": 12, "y1": 6},
                   "obstructs": []});
    let b = json!({"id": "b", "bbox": {"x0": 0, "y0": 0, "x1": 6, "y1": 10},
                   "pins": [{"name": "p", "x": 1, "y": 3, "layer": "m2"},
                            {"name": "q", "x": 5, "y": 3, "layer": "m2"}],
                   "obstructs": []});
    let mut routing = json_of("channel", "problem.json")["routing"].clone();
    routing["pairs"] = json!([]);
    let case = Case {
        problem: json!({
            "schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
            "blocks": [a, b], "min_spacing": 0,
            "nets": [{"name": "w", "pins": [
                {"block": "b", "pin": "p"}, {"block": "b", "pin": "q"}
            ]}],
            "routing": routing
        }),
        plan: json!({"device_groups": [{"id": "a"}, {"id": "b"}]}),
        placement: json!({
            "schema": "analog-pcell.placement/1", "dbu_nm": 1,
            "blocks": [{"id": "a", "x": m - 5, "y": 0}, {"id": "b", "x": m - 5, "y": 6}]
        }),
    };
    let routes = json!({
        "schema": "analog-pcell.routes/1", "dbu_nm": 1,
        "nets": [{"name": "w", "segments":
            [{"layer": "m2", "x0": m - 4, "y0": 9, "x1": m, "y1": 9}]}]
    });
    let report = case.compact_routes(&routes).unwrap();
    case.verify_routes(&routes, &report).unwrap();
    assert_eq!(size(&report)[0], 12);
    assert_eq!(report.slack[1].x, 0);
}

#[test]
fn a_ringed_placement_is_refused_by_name_before_any_compaction() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ring");
    let read = |name: &str| {
        serde_json::from_str::<Json>(&std::fs::read_to_string(fixture.join(name)).unwrap()).unwrap()
    };
    let typed = |placement: &Json| {
        let show = |e: analog_pcell::InputError| e.to_string();
        (
            Problem::from_json(&read("problem.json").to_string())
                .map_err(show)
                .unwrap(),
            LayoutPlan::from_json(&read("plan.json").to_string())
                .map_err(show)
                .unwrap(),
            Placement::from_json(&placement.to_string())
                .map_err(show)
                .unwrap(),
        )
    };
    let message = |stage: &str| {
        format!(
            "layout plan: device_groups[0].encloses: {stage} does not support enclosure (guard rings): ring \"guard\" encloses other groups"
        )
    };
    let routes =
        Routes::from_json(r#"{"schema": "analog-pcell.routes/1", "dbu_nm": 1, "nets": []}"#)
            .unwrap();

    // A legal ringed placement passes the checker and is then refused: the
    // rows of a compaction do not model a ring's walls.
    let (problem, plan, legal) = typed(&read("pass.json"));
    assert!(check(&problem, &plan, &legal).unwrap().satisfied);
    let refused = compact(&problem, &plan, &legal).unwrap_err();
    assert!(
        matches!(&refused, CompactError::Input(e) if e.document == analog_pcell::Document::LayoutPlan && e.path == "device_groups[0].encloses"),
        "{refused:?}"
    );
    assert_eq!(refused.to_string(), message("compaction"));
    assert_eq!(
        compact_routes(&problem, &plan, &legal, &routes)
            .unwrap_err()
            .to_string(),
        message("compaction")
    );
    // A broken one is reported with the checker's report first.
    let (_, _, broken) = typed(&read("fail.json"));
    assert!(matches!(
        compact(&problem, &plan, &broken),
        Err(CompactError::Violations(_))
    ));
    assert!(matches!(
        compact_routes(&problem, &plan, &broken, &routes),
        Err(CompactError::Violations(_))
    ));

    // The command exits 2 with the diagnostic on standard error, with or
    // without a routes document.
    let routes_file = std::env::temp_dir().join(format!(
        "analog-pcell-empty-routes-{}.json",
        std::process::id()
    ));
    std::fs::write(
        &routes_file,
        r#"{"schema": "analog-pcell.routes/1", "dbu_nm": 1, "nets": []}"#,
    )
    .unwrap();
    let runs = [
        Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
            .arg("compact")
            .arg("--problem")
            .arg(fixture.join("problem.json"))
            .arg("--placement")
            .arg(fixture.join("pass.json"))
            .output()
            .unwrap(),
        Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
            .arg("compact")
            .arg("--problem")
            .arg(fixture.join("problem.json"))
            .arg("--placement")
            .arg(fixture.join("pass.json"))
            .arg("--routes")
            .arg(&routes_file)
            .output()
            .unwrap(),
    ];
    std::fs::remove_file(&routes_file).unwrap();
    for output in runs {
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.ends_with(
                "layout plan: device_groups[0].encloses: compaction does not support enclosure (guard rings): ring \"guard\" encloses other groups\n"
            ),
            "{stderr}"
        );
        assert!(output.stdout.is_empty());
    }
}
