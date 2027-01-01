//! The `analog-pcell` command line.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use analog_pcell::{
    check, compact, compact_routes, pattern, place, route, CompactError, ComposeSetup, Document,
    EmitError, InputError, LayoutPlan, Options, PatternOptions, PatternReport, PatternRequest,
    PlaceReport, Placement, Problem, Report, RouteCompaction, RouteOutcome, RouteReport, Routes,
    Search, Status,
};
use serde::Serialize;

/// Seed `place` uses when none is given.
const DEFAULT_SEED: u64 = 0;
/// Move budget `place` uses when none is given.
const DEFAULT_MOVES: u64 = 10_000;

const USAGE: &str = "usage: analog-pcell check --problem <file> --placement <file>
       analog-pcell place --problem <file> [--seed <n>] [--moves <n>]
       analog-pcell route --problem <file> --placement <file>
       analog-pcell compact --problem <file> --placement <file> [--routes <file>]
       analog-pcell pattern --request <file>
       analog-pcell emit --problem <file> --placement <file> --setup <file> --output <file>
                         [--routes <file>]

check prints a JSON report of the constraints the placement breaks.
place prints a JSON report of a placement it searched for, with the area,
wirelength, dead space, seed, moves used and the checker's verdict.
route prints a JSON report of the matched nets it wired about their axes,
with each net's route, widths, lengths and resistance, each pair's
mismatch, and the route checker's verdict on the routes.
compact prints a JSON report of the placement shrunk to the least width and
height its topology allows, with a certificate of what holds each, each
block's slack, and the wirelength before and after. The topology includes
every guard ring's enclosure. With --routes it stretches
the routes with the placement, or says that they must be redrawn.
pattern prints a JSON report of the unit-cell pattern it made for the
ratioed devices of the request: the array, the search that filled it, and
for every device and pair the centroid offset, dispersion and residuals
under unit linear and quadratic gradients.
emit writes a klt gen-compose request, with explicit origins in micrometres,
for a placement the checker accepts, to the output file. With --routes it
also hands the planner's routes to klt as the paths it draws, after the
route checker has found them sound.
A layout-plan group whose encloses is nonempty is a guard ring around the
groups it names, drawn by the ring field of that group's block. check, place
and compact judge it by its frame: the members inside the cavity, their
clearance to the walls, a keep-out the cavity holds still in it, and at least
1 between the ring and every block it does not enclose. route, and compact
with --routes, take the walls as their obstacle, so wires may use the cavity
and the openings. emit refuses a ringed plan, naming the ring.
The layout plan is read from the path the problem names, relative to it.
Exit status: 0 satisfied, placed, routed without a defect or a pattern,
or a request written, 1 violations (also an input compact refuses), no placement,
no route, routes compact says to redraw, a defect or a placement emit refuses,
2 the inputs could not be used.";

fn read(document: Document, path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map_err(|e| format!("{document}: cannot read {}: {e}", path.display()))
}

fn load(problem_path: &Path) -> Result<(Problem, LayoutPlan), String> {
    let show = |e: InputError| e.to_string();
    let problem = Problem::from_json(&read(Document::Problem, problem_path)?).map_err(show)?;
    let plan_path = problem_path
        .parent()
        .unwrap_or(Path::new(""))
        .join(&problem.layout_plan);
    let plan = LayoutPlan::from_json(&read(Document::LayoutPlan, &plan_path)?).map_err(show)?;
    Ok((problem, plan))
}

fn run_check(problem_path: &Path, placement_path: &Path) -> Result<Report, String> {
    let (problem, plan) = load(problem_path)?;
    let placement = Placement::from_json(&read(Document::Placement, placement_path)?)
        .map_err(|e| e.to_string())?;
    check(&problem, &plan, &placement).map_err(|e| e.to_string())
}

fn run_place(problem_path: &Path, seed: u64, moves: u64) -> Result<PlaceReport, String> {
    let (problem, plan) = load(problem_path)?;
    place(&problem, &plan, &Options { seed, moves }).map_err(|e| e.to_string())
}

fn run_route(problem_path: &Path, placement_path: &Path) -> Result<RouteReport, String> {
    let (problem, plan) = load(problem_path)?;
    let placement = Placement::from_json(&read(Document::Placement, placement_path)?)
        .map_err(|e| e.to_string())?;
    route(&problem, &plan, &placement).map_err(|e| e.to_string())
}

/// Prints the compaction report; `false` when the placement breaks a
/// constraint, whose report is then printed instead.
fn run_compact(
    problem_path: &Path,
    placement_path: &Path,
    routes_path: Option<&Path>,
) -> Result<bool, String> {
    let (problem, plan) = load(problem_path)?;
    let placement = Placement::from_json(&read(Document::Placement, placement_path)?)
        .map_err(|e| e.to_string())?;
    let result = match routes_path {
        Some(path) => {
            let routes =
                Routes::from_json(&read(Document::Routes, path)?).map_err(|e| e.to_string())?;
            compact_routes(&problem, &plan, &placement, &routes)
        }
        None => compact(&problem, &plan, &placement),
    };
    match result {
        Ok(report) => {
            let redraw = matches!(report.routes, Some(RouteCompaction::Redraw { .. }));
            emit(&report).map(|()| !redraw)
        }
        Err(CompactError::Violations(report)) => emit(&report).map(|()| false),
        Err(CompactError::RouteViolations(report)) => emit(&report).map(|()| false),
        Err(e) => Err(e.to_string()),
    }
}

fn run_pattern(request_path: &Path) -> Result<PatternReport, String> {
    let request = PatternRequest::from_json(&read(Document::PatternRequest, request_path)?)
        .map_err(|e| e.to_string())?;
    pattern(
        &request,
        &PatternOptions {
            search: Search::Auto,
        },
    )
    .map_err(|e| e.to_string())
}

/// Writes the request to `output`; `false` when the placement or the routes
/// break a constraint, whose report is then printed instead.
fn run_emit(
    problem_path: &Path,
    placement_path: &Path,
    setup_path: &Path,
    routes_path: Option<&Path>,
    output: &Path,
) -> Result<bool, String> {
    let (problem, plan) = load(problem_path)?;
    let placement = Placement::from_json(&read(Document::Placement, placement_path)?)
        .map_err(|e| e.to_string())?;
    let setup = ComposeSetup::from_json(&read(Document::ComposeSetup, setup_path)?)
        .map_err(|e| e.to_string())?;
    let routes = match routes_path {
        Some(path) => {
            Some(Routes::from_json(&read(Document::Routes, path)?).map_err(|e| e.to_string())?)
        }
        None => None,
    };
    let base = setup_path.parent().unwrap_or(Path::new(""));
    let request =
        match analog_pcell::emit(&problem, &plan, &placement, &setup, base, routes.as_ref()) {
            Ok(request) => request,
            Err(EmitError::Violations(report)) => {
                emit(&report)?;
                return Ok(false);
            }
            Err(EmitError::RouteViolations(report)) => {
                emit(&report)?;
                return Ok(false);
            }
            Err(e) => return Err(e.to_string()),
        };
    let json = serde_json::to_string_pretty(&request).map_err(|e| e.to_string())?;
    std::fs::write(output, format!("{json}\n"))
        .map_err(|e| format!("{}: cannot write: {e}", output.display()))?;
    Ok(true)
}

fn emit<T: Serialize>(value: &T) -> Result<(), String> {
    let json = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    writeln!(std::io::stdout().lock(), "{json}").map_err(|e| e.to_string())
}

/// A routed outcome whose routes the checker found sound.
fn routed(outcome: &RouteOutcome) -> bool {
    matches!(outcome, RouteOutcome::Routed { check, .. } if check.satisfied)
}

enum Command {
    Check {
        problem: PathBuf,
        placement: PathBuf,
    },
    Place {
        problem: PathBuf,
        seed: u64,
        moves: u64,
    },
    Route {
        problem: PathBuf,
        placement: PathBuf,
    },
    Compact {
        problem: PathBuf,
        placement: PathBuf,
        routes: Option<PathBuf>,
    },
    Pattern {
        request: PathBuf,
    },
    Emit {
        problem: PathBuf,
        placement: PathBuf,
        setup: PathBuf,
        routes: Option<PathBuf>,
        output: PathBuf,
    },
}

/// Pairs each argument with the next as a flag and its value.
fn flags(args: &[OsString]) -> Option<Vec<(&str, &OsStr)>> {
    let mut out = Vec::new();
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return None;
        };
        let flag = flag.to_str()?;
        if !flag.starts_with("--") || out.iter().any(|(seen, _)| *seen == flag) {
            return None;
        }
        out.push((flag, value.as_os_str()));
    }
    Some(out)
}

fn arguments(args: &[OsString]) -> Option<Command> {
    let (command, rest) = args.split_first()?;
    let flags = flags(rest)?;
    let known: &[&str] = match command.to_str()? {
        "check" | "route" => &["--problem", "--placement"],
        "compact" => &["--problem", "--placement", "--routes"],
        "place" => &["--problem", "--seed", "--moves"],
        "pattern" => &["--request"],
        "emit" => &[
            "--problem",
            "--placement",
            "--setup",
            "--routes",
            "--output",
        ],
        _ => return None,
    };
    if flags.iter().any(|(f, _)| !known.contains(f)) {
        return None;
    }
    let value = |name: &str| flags.iter().find(|(f, _)| *f == name).map(|(_, v)| *v);
    let path = |name: &str| value(name).map(PathBuf::from);
    match command.to_str()? {
        "check" => Some(Command::Check {
            problem: path("--problem")?,
            placement: path("--placement")?,
        }),
        "route" => Some(Command::Route {
            problem: path("--problem")?,
            placement: path("--placement")?,
        }),
        "compact" => Some(Command::Compact {
            problem: path("--problem")?,
            placement: path("--placement")?,
            routes: path("--routes"),
        }),
        "pattern" => Some(Command::Pattern {
            request: path("--request")?,
        }),
        "emit" => Some(Command::Emit {
            problem: path("--problem")?,
            placement: path("--placement")?,
            setup: path("--setup")?,
            routes: path("--routes"),
            output: path("--output")?,
        }),
        "place" => Some(Command::Place {
            problem: path("--problem")?,
            seed: match value("--seed") {
                Some(n) => n.to_str()?.parse().ok()?,
                None => DEFAULT_SEED,
            },
            moves: match value("--moves") {
                Some(n) => n.to_str()?.parse().ok()?,
                None => DEFAULT_MOVES,
            },
        }),
        _ => None,
    }
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if matches!(args.as_slice(), [a] if a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let printed = match arguments(&args) {
        Some(Command::Check { problem, placement }) => run_check(&problem, &placement)
            .and_then(|report| emit(&report).map(|()| report.satisfied)),
        Some(Command::Place {
            problem,
            seed,
            moves,
        }) => run_place(&problem, seed, moves)
            .and_then(|report| emit(&report).map(|()| report.outcome.status() == Status::Placed)),
        Some(Command::Route { problem, placement }) => run_route(&problem, &placement)
            .and_then(|report| emit(&report).map(|()| routed(&report.outcome))),
        Some(Command::Compact {
            problem,
            placement,
            routes,
        }) => run_compact(&problem, &placement, routes.as_deref()),
        Some(Command::Pattern { request }) => {
            run_pattern(&request).and_then(|report| emit(&report).map(|()| true))
        }
        Some(Command::Emit {
            problem,
            placement,
            setup,
            routes,
            output,
        }) => run_emit(&problem, &placement, &setup, routes.as_deref(), &output),
        None => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match printed {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}
