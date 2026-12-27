#!/usr/bin/env python3
"""Place a committed problem, emit its `klt gen-compose` request, and run `klt` on it.

`klt` (the `klayout-tools` command) is run only as an external program, never
imported. A placed case directory holds the requests sent to `klt`, the
planner documents, and the answers this repository relies on:

    case.json                  the klt and PDK versions the case is pinned to,
                               and the `place` seed and move budget
    blocks.json                one `klt.gen.request/1` per block, with an `id`
    plan.json                  the `klt.layout_plan.request/1` the problem names
    problem.json               the `analog-pcell.problem/1`
    compose-setup.json         the `analog-pcell.compose_setup/1`: where each
                               block's `klt gen` response is written, the
                               labels, the routing plane and the output cell
    drc-request.json           the `klt.drc.request/1` for the composed stream
    results/compose.json       the recorded gen-compose answer
    results/drc.json           the recorded drc answer

Commands
    check     place, emit, generate, compose and check DRC in a temporary
              directory with the pinned build, and compare the answers with
              what is committed
    update    the same, rewriting results/
    selftest  check that the committed gen-compose answer places every block
              where a fresh `place` puts it; needs the analog-pcell binary,
              but neither klt nor a PDK

Exit codes
    0  every stage passed and the regenerated output equals the committed files
    1  every stage passed, but a regenerated result differs from the committed
       one, or a block is not composed where the placement put it
    2  usage or environment error, including a klt build off the pin, no
       placement found, and a request `emit` refuses
    3  klt ran, but a stage failed: an unrouted net or a DRC violation (update
       still records it)
"""

import argparse
import importlib.util
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

DEFAULT_CASE = Path(__file__).resolve().parent.parent / "fixtures" / "placed-ota"
DEFAULT_BINARY = Path(__file__).resolve().parent.parent / "target" / "debug" / "analog-pcell"
DEFAULT_SEED = 7
DEFAULT_MOVES = 20000
GEN_REQUEST_SCHEMA = "klt.gen.request/1"


def load_case_module():
    """The helpers of `klt-case.py`, which a hyphen keeps from a plain import."""
    spec = importlib.util.spec_from_file_location("klt_case", Path(__file__).with_name("klt-case.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


case = load_case_module()
CaseError = case.CaseError
EXIT_OK, EXIT_DRIFT, EXIT_USAGE, EXIT_FAILED = case.EXIT_OK, case.EXIT_DRIFT, case.EXIT_USAGE, case.EXIT_FAILED
COPIED = ("plan.json", "problem.json", "compose-setup.json", "drc-request.json")


def run_planner(binary, arguments, work, json_output=True):
    command = binary.split() + arguments
    try:
        done = subprocess.run(command, cwd=work, capture_output=True, text=True, check=False)
    except OSError as error:
        raise CaseError(f"cannot run {binary!r}: {error.strerror or error}; pass --analog-pcell '<command>'") from error
    if done.returncode != 0:
        detail = (done.stderr or done.stdout).strip().splitlines()
        raise CaseError(f"analog-pcell {arguments[0]} exited {done.returncode}: {detail[-1] if detail else 'no output'}")
    if not json_output:
        return None
    try:
        return json.loads(done.stdout)
    except ValueError as error:
        raise CaseError(f"analog-pcell {arguments[0]}: stdout is not JSON: {error}") from error


def place(binary, work, seed, moves, say):
    report = run_planner(binary, ["place", "--problem", "problem.json", "--seed", str(seed), "--moves", str(moves)], work)
    outcome = report["outcome"]
    if outcome.get("status") != "placed":
        cause = outcome.get("cause") or outcome.get("broken") or outcome.get("status")
        raise CaseError(f"analog-pcell place: no placement (status {outcome.get('status')}): {cause}")
    placement = outcome["placement"]
    case.write_json(work / "placement.json", placement)
    say(f"analog-pcell place: seed {seed}, {report['moves_used']} moves, area {outcome['area']}, wirelength {outcome['wirelength']}")
    for block in placement["blocks"]:
        say(f"  {block['id']}: origin ({block['x']}, {block['y']}) dbu, {block.get('orientation', 'none')}")
    return placement


def placed_box(block, problem_block):
    """The placed bounding box of one block, in integer database units."""
    x0, y0, x1, y1 = (problem_block["bbox"][key] for key in ("x0", "y0", "x1", "y1"))
    orientation = block.get("orientation", "none")
    if orientation in ("mirror_x", "rotate_180"):
        x0, x1 = -x1, -x0
    if orientation in ("mirror_y", "rotate_180"):
        y0, y1 = -y1, -y0
    return (x0 + block["x"], y0 + block["y"], x1 + block["x"], y1 + block["y"])


def grid_count(um, dbu):
    """Convert a coordinate to dbu, allowing only floating-point roundoff."""
    steps = um / dbu
    if not math.isfinite(steps):
        return None
    nearest = round(steps)
    if abs(steps - nearest) > 8 * sys.float_info.epsilon * max(1.0, abs(steps)):
        return None
    return nearest


def placement_differences(problem, placement, compose):
    """One message per block `klt gen-compose` did not place where the placement did."""
    messages = []
    dbu = compose.get("dbu_um")
    if not isinstance(dbu, (int, float)) or not math.isfinite(dbu) or dbu <= 0:
        return [f"klt gen-compose reports invalid dbu_um {dbu!r}"]
    shapes = {block["id"]: block for block in problem["blocks"]}
    origins = {block["id"]: block for block in placement["blocks"]}
    composed = {block["id"]: block for block in compose.get("blocks") or []}
    for identifier, shape in shapes.items():
        if identifier not in composed:
            messages.append(f"block '{identifier}': placed, not composed")
            continue
        expected_um = tuple(value * problem["dbu_nm"] / 1000 for value in placed_box(origins[identifier], shape))
        bbox = composed[identifier]["bbox_um"]
        expected = tuple(grid_count(value, dbu) for value in expected_um)
        found = tuple(grid_count(bbox[key], dbu) for key in ("x0", "y0", "x1", "y1"))
        if None in found:
            messages.append(f"block '{identifier}': composed bbox_um {bbox} is off the {dbu} um grid")
        elif None in expected:
            messages.append(f"block '{identifier}': expected bbox {expected_um} um is off the {dbu} um compose grid")
        elif expected != found:
            messages.append(f"block '{identifier}': expected bbox {expected}, composed {found}, in compose database units")
    for identifier in composed:
        if identifier not in shapes:
            messages.append(f"block '{identifier}': composed, not placed")
    return messages


def stage_summary(compose, drc):
    nets = compose.get("nets") or []
    unrouted = len(compose.get("unrouted_nets") or [])
    lines = [
        f"klt gen-compose: {len(nets) - unrouted} of {len(nets)} nets routed, "
        f"{len(compose.get('warnings') or [])} warning(s), cell bbox {case.box(compose['bbox_um'])}"
    ]
    for net in nets:
        lines.append(f"  net {net['net']}: {net.get('status')}, {net.get('route_length_um')} um")
    for warning in compose.get("warnings") or []:
        lines.append(f"  warning: {warning}")
    coverage = drc.get("coverage") or {}
    lines.append(
        f"klt drc: {drc.get('status')}, {drc.get('violation_count')} violation(s), "
        f"{case.count(coverage.get('checked'))} rule(s) checked, {case.count(coverage.get('inapplicable'))} inapplicable"
    )
    for violation in drc.get("violations") or []:
        lines.append(f"  violation: {violation.get('rule')}: {violation.get('description')}")
    return lines


def stage_problems(compose, drc, misplaced):
    problems = []
    unrouted = compose.get("unrouted_nets") or []
    if unrouted:
        problems.append(f"klt gen-compose left {len(unrouted)} net(s) unrouted: {', '.join(unrouted)}")
        for net in compose.get("nets") or []:
            if net.get("net") in unrouted:
                for leg in net.get("legs") or []:
                    if not leg.get("routed") and leg.get("reason"):
                        problems.append(f"  {net['net']}: {leg['reason'].split('; plane climb')[0]}")
    if drc.get("status") != "clean":
        counts = ", ".join(f"{rule} x{total}" for rule, total in sorted((drc.get("rule_counts") or {}).items()))
        problems.append(
            f"klt drc status is {drc.get('status')!r} with {drc.get('violation_count')} violation(s): {counts or 'none listed'}"
        )
    problems.extend(misplaced)
    return problems


def regenerate(klt, binary, case_dir, work, say):
    pins = case.load_json(case_dir / "case.json")
    if not klt:
        klt = f"uvx --from klayout-tools=={pins['klt_version']} klt"
    say(f"klt: {klt}")
    version = case.run_klt(klt, ["version", "--format", "json"], work)
    case.check_version(version, pins)
    say(
        f"klt version: {version['version']}, commit {version.get('git_commit')}, "
        f"KLayout {version.get('klayout_version')}; pinned to klayout-tools {pins['klt_version']}"
    )
    say(f"PDK: {pins['pdk_variant']}, {pins['pdk_version']}")
    for name in COPIED:
        shutil.copyfile(case_dir / name, work / name)
    requests = case.load_json(case_dir / "blocks.json")
    for request in requests:
        if request.get("schema") != GEN_REQUEST_SCHEMA:
            raise CaseError(
                f"blocks.json: {request.get('id')!r} declares {request.get('schema')!r}, not {GEN_REQUEST_SCHEMA}"
            )
    by_id = {request.get("id"): request for request in requests}
    if len(by_id) != len(requests) or not all(by_id):
        raise CaseError("blocks.json: every block needs an id, and no two blocks share one")
    setup = case.load_json(work / "compose-setup.json")
    for entry in setup["blocks"]:
        if "generator_report" not in entry:
            raise CaseError(f"compose-setup.json: block {entry['id']!r}: this script generates one response per rigid block")
        if entry["id"] not in by_id:
            raise CaseError(f"compose-setup.json: blocks.json has no request for block {entry['id']!r}")
        report = case.run_klt(klt, case.gen_arguments(by_id[entry["id"]]), work)
        case.check_build(report, pins, f"klt gen {entry['id']}")
        # klt emits paths relative to its working directory. The report is saved
        # elsewhere, so record the stream's location before moving the report.
        report["gds_path"] = str((work / report["gds_path"]).absolute())
        case.write_json(work / entry["generator_report"], report)
        say(f"klt gen {entry['id']}: bbox {case.box(report['bbox_um'])}, {len(report.get('ports') or [])} ports")
    placement = place(binary, work, pins.get("seed", DEFAULT_SEED), pins.get("moves", DEFAULT_MOVES), say)
    run_planner(
        binary,
        ["emit", "--problem", "problem.json", "--placement", "placement.json", "--setup", "compose-setup.json", "--output", "compose-request.json"],
        work,
        json_output=False,
    )
    say("analog-pcell emit: wrote compose-request.json")
    results = {}
    for stage in ("compose", "drc"):
        verb, request_file, _ = case.STAGES[stage]
        report = case.run_klt(klt, [verb, request_file, "--format", "json"], work)
        case.check_build(report, pins, f"klt {verb}")
        results[stage] = report
    problem = case.load_json(work / "problem.json")
    return problem, placement, results


def record_results(fresh, work):
    results = {stage: case.recorded(stage, report) for stage, report in fresh.items()}
    # Compose echoes absolute stream paths. Keep the recording independent of the work directory.
    results["compose"]["blocks"] = [
        dict(block, source_path=os.path.relpath(block["source_path"], work))
        for block in results["compose"]["blocks"]
    ]
    return results


def compare_results(case_dir, results):
    return [
        (f"results/{stage}.json", case.differences(case.load_json(case_dir / "results" / f"{stage}.json"), results[stage], ""))
        for stage in ("compose", "drc")
    ]


def command_check(args, update):
    case_dir = Path(args.case)
    binary = args.analog_pcell or (str(DEFAULT_BINARY) if DEFAULT_BINARY.exists() else "analog-pcell")
    temporary = None if args.work_dir else tempfile.mkdtemp(prefix="klt-emit.")
    work = Path(args.work_dir) if args.work_dir else Path(temporary)
    work.mkdir(parents=True, exist_ok=True)
    try:
        say = print
        say(f"analog-pcell: {binary}")
        problem, placement, fresh = regenerate(args.klt, binary, case_dir, work, say)
        for line in stage_summary(fresh["compose"], fresh["drc"]):
            say(line)
        misplaced = placement_differences(problem, placement, fresh["compose"])
        problems = stage_problems(fresh["compose"], fresh["drc"], misplaced)
        results = record_results(fresh, work)
        if update:
            for stage, result in results.items():
                case.write_json(case_dir / "results" / f"{stage}.json", result)
            print(f"wrote {case_dir / 'results'}/")
        found = [("results/compose.json blocks", misplaced)]
        found.extend(compare_results(case_dir, results))
        return case.verdict(found, problems, "regenerated output equals the committed files")
    except CaseError as error:
        sys.stdout.flush()
        print(f"klt-emit: error: {error}", file=sys.stderr)
        return EXIT_USAGE
    finally:
        if temporary:
            shutil.rmtree(temporary, ignore_errors=True)


def command_selftest(args):
    case_dir = Path(args.case)
    binary = args.analog_pcell or (str(DEFAULT_BINARY) if DEFAULT_BINARY.exists() else "analog-pcell")
    failures = 0
    passed = 0

    def report(ok, description, detail=""):
        nonlocal failures, passed
        if ok:
            passed += 1
            print(f"ok      {description}")
        else:
            failures += 1
            print(f"FAILED  {description}" + (f"\n        {detail}" if detail else ""), file=sys.stderr)

    try:
        pins = case.load_json(case_dir / "case.json")
        problem = case.load_json(case_dir / "problem.json")
        committed = case.load_json(case_dir / "results" / "compose.json")
        with tempfile.TemporaryDirectory(prefix="klt-emit-selftest.") as scratch:
            for name in ("plan.json", "problem.json"):
                shutil.copyfile(case_dir / name, Path(scratch) / name)
            placement = place(binary, Path(scratch), pins.get("seed", DEFAULT_SEED), pins.get("moves", DEFAULT_MOVES), lambda line: None)
    except (CaseError, OSError, ValueError, KeyError) as error:
        print(f"klt-emit: error: {error}", file=sys.stderr)
        return EXIT_USAGE

    messages = placement_differences(problem, placement, committed)
    report(not messages, "a fresh place agrees with every block of the committed gen-compose answer", "\n        ".join(messages))
    finer = placement_differences(problem, placement, dict(committed, dbu_um=committed["dbu_um"] / 2))
    report(not finer, "the same composed boxes compare equal on a finer grid", "\n        ".join(finer))
    for block in placement["blocks"]:
        shifted = [dict(other, x=other["x"] + 10) if other["id"] == block["id"] else other for other in placement["blocks"]]
        named = placement_differences(problem, dict(placement, blocks=shifted), committed)
        report(bool(named), f"a placement that moves {block['id']} by ten database units is told apart", "\n        ".join(named))
    off_grid = case.replaced(committed, "blocks.0.bbox_um.x1", committed["blocks"][0]["bbox_um"]["x1"] + committed["dbu_um"] / 4)
    messages = placement_differences(problem, placement, off_grid)
    report(len(messages) == 1 and "off the" in messages[0], "a composed box a quarter step off-grid is refused", "\n        ".join(messages))
    provenance = committed.get("provenance") or {}
    report(
        provenance.get("klt_version") == pins["klt_version"],
        "the committed answer was written by the pinned klt",
        f"klt {provenance.get('klt_version')!r}, pinned {pins['klt_version']}",
    )
    print(f"{passed} passed, {failures} failed")
    return EXIT_OK if not failures else EXIT_DRIFT


def main(argv):
    parser = argparse.ArgumentParser(description="Place a committed problem, emit its klt gen-compose request, and run klt on it.")
    commands = parser.add_subparsers(dest="command", required=True)
    for name, help_text in (("check", "regenerate and compare with the committed results"), ("update", "regenerate and rewrite the committed results")):
        command = commands.add_parser(name, help=help_text)
        command.add_argument("--case", default=str(DEFAULT_CASE), help="the case directory")
        command.add_argument("--klt", default="", help="the klt command to run (default: uvx --from klayout-tools==<pin> klt)")
        command.add_argument("--analog-pcell", default="", help="the analog-pcell command to run (default: target/debug/analog-pcell, else analog-pcell)")
        command.add_argument("--work-dir", default="", help="keep the outputs in this directory instead of a temporary one")
    command = commands.add_parser("selftest", help="check the committed gen-compose answer against a fresh place; needs no klt")
    command.add_argument("--case", default=str(DEFAULT_CASE), help="the case directory")
    command.add_argument("--analog-pcell", default="", help="the analog-pcell command to run")
    args = parser.parse_args(argv)
    if args.command == "check":
        return command_check(args, update=False)
    if args.command == "update":
        return command_check(args, update=True)
    return command_selftest(args)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
