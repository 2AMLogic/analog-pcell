//! Compaction against hand-derived fixtures, a committed report and an
//! exhaustive reference.

use std::path::PathBuf;
use std::process::{Command, Output};

use analog_pcell::{
    check, compact, verify_compaction, CompactError, CompactReport, LayoutPlan, Placement, Problem,
    Proves, TermKind,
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
    let path = |name: &str| directory(case).join(name);
    Command::new(env!("CARGO_BIN_EXE_analog-pcell"))
        .arg("compact")
        .arg("--problem")
        .arg(path("problem.json"))
        .arg("--placement")
        .arg(path("placement.json"))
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
