//! The `analog-pcell` command line.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use analog_pcell::{check, Document, InputError, LayoutPlan, Placement, Problem, Report};

const USAGE: &str = "usage: analog-pcell check --problem <file> --placement <file>

Prints a JSON report of the constraints the placement breaks.
The layout plan is read from the path the problem names, relative to it.
Exit status: 0 satisfied, 1 violations, 2 the inputs could not be checked.";

fn read(document: Document, path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map_err(|e| format!("{document}: cannot read {}: {e}", path.display()))
}

fn run(problem_path: &Path, placement_path: &Path) -> Result<Report, String> {
    let show = |e: InputError| e.to_string();
    let problem = Problem::from_json(&read(Document::Problem, problem_path)?).map_err(show)?;
    let plan_path = problem_path
        .parent()
        .unwrap_or(Path::new(""))
        .join(&problem.layout_plan);
    let plan = LayoutPlan::from_json(&read(Document::LayoutPlan, &plan_path)?).map_err(show)?;
    let placement =
        Placement::from_json(&read(Document::Placement, placement_path)?).map_err(show)?;
    check(&problem, &plan, &placement).map_err(show)
}

fn arguments(args: &[OsString]) -> Option<(PathBuf, PathBuf)> {
    let [command, first, x, second, y] = args else {
        return None;
    };
    if command != "check" {
        return None;
    }
    let (problem, placement) = match (first.to_str()?, second.to_str()?) {
        ("--problem", "--placement") => (x, y),
        ("--placement", "--problem") => (y, x),
        _ => return None,
    };
    Some((problem.into(), placement.into()))
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if matches!(args.as_slice(), [a] if a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let Some((problem, placement)) = arguments(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let printed = run(&problem, &placement).and_then(|report| {
        let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        writeln!(std::io::stdout().lock(), "{json}").map_err(|e| e.to_string())?;
        Ok(report.satisfied)
    });
    match printed {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}
