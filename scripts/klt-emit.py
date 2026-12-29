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
    lvs-request.json           the `klt.lvs.request/1` for the same stream
    ota5.spice                 the reference netlist named by the LVS request
    results/compose.json       the recorded gen-compose answer
    results/drc.json           the recorded drc answer
    results/lvs.json           the recorded lvs answer
    results/lvs-mismatches.json
                               for a case whose `case.json` has
                               `lvs_mismatches` (`name`, `device`, `body`),
                               the lvs answer on a copy of the reference with
                               that one device's body moved to that net; each
                               must be a mismatch
    results/route.json         the recorded route report, for a case whose
                               problem routes; its `outcome.routes` is the
                               routes document `emit --routes` hands to `klt`
    results/drawn.json         for a routed case whose `case.json` has
                               `drawn_layers`, the wires, pads and cuts read
                               from the composed stream (`klt-drawn.py`)

`fixtures/placed-ota` runs on `sky130A`, `fixtures/placed-ota-gf180mcu`
on `gf180mcuD` and `fixtures/placed-ota-sg13g2` on `ihp-sg13g2`; `--case`
selects one. Nothing here depends on the process: `case.json` names the
variant and the pins. The three OTA cases share their symmetry axes and nets
through `fixtures/placed-ota.shared.json`, which
`scripts/shared-constraints.py` keeps each `problem.json` equal to.

A case whose problem declares `routing.pairs` or `routing.route_unpaired` is
routed between `place` and `emit`: `analog-pcell route` wires those nets, `emit --routes` hands the
routes to `klt gen-compose` as the paths it draws, and the script judges the
drawn result: every leg `klt` reports for a named path is `routed`, and the
two nets of a pair the router reports as `mirrored` have the same
`route_length_um` to within one database unit. `fixtures/routed-pair` is
such a case, and so are `fixtures/routed-tail`, `fixtures/routed-ota`,
`fixtures/routed-ota-gf180mcu` and `fixtures/routed-ota-sg13g2`, which have no
pair. A path there runs from pin centre to pin centre and klt adds no stub length to it, so the lengths agree to floating-point roundoff. A case
with `drawn_layers` in `case.json`, such as `fixtures/routed-ota`, also has
what `klt` drew compared with the routes shape by shape, since a path can move
and keep its length. `fixtures/routed-ota` is the circuit of
`fixtures/placed-ota` and shares its axes and nets, as
`fixtures/routed-ota-gf180mcu` does for `fixtures/placed-ota-gf180mcu`,
without that case's tap ties, and `fixtures/routed-ota-sg13g2` for
`fixtures/placed-ota-sg13g2`.

Commands
    check     place, emit, generate, compose and run DRC and LVS in a temporary
              directory with the pinned build, and compare the answers with
              what is committed
    update    the same, rewriting results/
    selftest  check the recorded placement and pin-anchored LVS match with
              the analog-pcell binary alone

Exit codes
    0  every stage passed and the regenerated output equals the committed files
    1  every stage passed, but a regenerated result differs from the committed
       one, or a selftest check failed
    2  usage or environment error, including a klt build off the pin, no
       placement found, and a request `emit` refuses
    3  a stage failed (unrouted net, misplaced block, DRC violation or LVS
       mismatch). Update still records the results.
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


def load_module(filename):
    """A sibling script, which a hyphen keeps from a plain import."""
    spec = importlib.util.spec_from_file_location(filename[:-3].replace("-", "_"), Path(__file__).with_name(filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


case = load_module("klt-case.py")
geometry = load_module("klt-drawn.py")
CaseError = case.CaseError
EXIT_OK, EXIT_DRIFT, EXIT_USAGE, EXIT_FAILED = case.EXIT_OK, case.EXIT_DRIFT, case.EXIT_USAGE, case.EXIT_FAILED
COPIED = ("plan.json", "problem.json", "compose-setup.json", "drc-request.json", "lvs-request.json")


def routed_case(problem):
    """Whether the problem asks the router for any net: a pair, or every unpaired one."""
    routing = problem.get("routing") or {}
    return bool(routing.get("pairs") or routing.get("route_unpaired"))


def route(binary, work, say):
    """Route the problem's nets and save the routes document emit reads."""
    report = run_planner(binary, ["route", "--problem", "problem.json", "--placement", "placement.json"], work)
    outcome = report["outcome"]
    if outcome.get("status") != "routed":
        cause = outcome.get("cause") or outcome.get("status")
        raise CaseError(f"analog-pcell route: no route (status {outcome.get('status')}): {cause}")
    if not outcome["check"]["satisfied"]:
        check = outcome["check"]
        defects = ", ".join(f"{d['kind']} {d.get('net', '')}".strip() for d in check["defects"][:5])
        raise CaseError(f"analog-pcell route: the route checker found {check['defect_count']} defect(s): {defects}")
    case.write_json(work / "routes.json", outcome["routes"])
    for pair in outcome["pairs"]:
        why = "" if pair["mirrored"] else f" ({pair['asymmetry']})"
        say(f"analog-pcell route: {pair['a']} mirrors {pair['b']} about {pair['axis']}: {pair['mirrored']}{why}")
    return report


def route_problems(route_report, compose, drawing=None):
    """What `klt` drew against what the planner asked for, for a routed case.

    `drawing`, for a case with `drawn_layers`, is (problem, placement, drawn
    record, layers), and adds the shape-by-shape comparison.
    """
    problems = []
    if drawing is not None:
        problem, placement, drawn, layers = drawing
        problems.extend(geometry.differences(problem, placement, route_report["outcome"]["routes"], drawn, layers))
    nets = {net["net"]: net for net in compose.get("nets") or []}
    for net in nets.values():
        for leg in net.get("legs") or []:
            if not leg.get("routed"):
                (a, b) = (f"{pin['block']}.{pin['port']}" for pin in leg["pins"])
                problems.append(f"klt gen-compose did not draw the path of {net['net']} between {a} and {b}: {leg.get('reason')}")
    dbu = compose.get("dbu_um")
    if not isinstance(dbu, (int, float)) or not math.isfinite(dbu) or dbu <= 0:
        problems.append(f"klt gen-compose reports invalid dbu_um {dbu!r}")
        return problems
    for pair in route_report["outcome"]["pairs"]:
        if not pair["mirrored"]:
            continue
        lengths = [nets.get(name, {}).get("route_length_um") for name in (pair["a"], pair["b"])]
        if any(length is None for length in lengths):
            problems.append(f"mirrored pair {pair['a']}/{pair['b']}: klt gen-compose reports no length for both nets")
        elif abs(lengths[0] - lengths[1]) > dbu:
            problems.append(f"mirrored pair {pair['a']}/{pair['b']}: klt gen-compose drew {lengths[0]} um and {lengths[1]} um, more than {dbu} um apart")
    return problems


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


def stage_problems(results, misplaced, route_report=None, drawing=None):
    compose = results["compose"]
    problems = []
    unrouted = compose.get("unrouted_nets") or []
    if unrouted:
        problems.append(f"klt gen-compose left {len(unrouted)} net(s) unrouted: {', '.join(unrouted)}")
        for net in compose.get("nets") or []:
            if net.get("net") in unrouted:
                for leg in net.get("legs") or []:
                    if not leg.get("routed") and leg.get("reason"):
                        problems.append(f"  {net['net']}: {leg['reason'].split('; plane climb')[0]}")
    if route_report is not None:
        problems.extend(route_problems(route_report, compose, drawing))
    return problems + case.verification_problems(results["drc"], results["lvs"]) + misplaced


def moved_body(netlist, device, body):
    """The reference netlist with the body of one MOS device moved to another net."""
    lines = netlist.splitlines()
    found = [index for index, line in enumerate(lines) if line.split()[:1] == [device]]
    if len(found) != 1:
        raise CaseError(f"lvs_mismatches: the reference has {len(found)} device line(s) for {device!r}, not one")
    # name, drain, gate, source, body, model, parameters
    fields = lines[found[0]].split()
    if len(fields) < 6 or fields[4] == body:
        raise CaseError(f"lvs_mismatches: the body of {device} cannot be moved to {body!r}")
    fields[4] = body
    lines[found[0]] = " ".join(fields)
    return "\n".join(lines) + "\n"


def run_mismatches(klt, pins, work, say):
    """LVS against each wrong reference the case lists, reduced to what is recorded."""
    records = []
    request = case.load_json(work / "lvs-request.json")
    netlist = (work / request["reference"]["netlist"]).read_text(encoding="utf-8")
    for wrong in pins.get("lvs_mismatches", []):
        name = f"lvs-{wrong['name']}"
        (work / f"{name}.spice").write_text(moved_body(netlist, wrong["device"], wrong["body"]), encoding="utf-8")
        reference = dict(request["reference"], netlist=f"{name}.spice")
        case.write_json(work / f"{name}-request.json", dict(request, reference=reference))
        report = case.run_klt(klt, ["lvs", f"{name}-request.json", "--format", "json"], work)
        case.check_build(report, pins, f"klt lvs ({wrong['name']})", pdk_expected=False)
        record = dict(wrong, **case.pick(report, ("status", "error_count", "category_error_counts")))
        say(f"klt lvs with the body of {wrong['device']} on {wrong['body']}: {record.get('status')}, {record.get('error_count')} error(s)")
        records.append(record)
    return records


def mismatch_problems(records):
    return [
        f"klt lvs does not reject the body of {record['device']} on {record['body']}: status {record.get('status')!r}"
        for record in records
        if record.get("status") != "mismatch"
    ]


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
    case.copy_lvs_reference(case_dir, work)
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
    problem = case.load_json(work / "problem.json")
    route_report = route(binary, work, say) if routed_case(problem) else None
    arguments = ["emit", "--problem", "problem.json", "--placement", "placement.json", "--setup", "compose-setup.json", "--output", "compose-request.json"]
    if route_report is not None:
        arguments += ["--routes", "routes.json"]
    run_planner(binary, arguments, work, json_output=False)
    say("analog-pcell emit: wrote compose-request.json")
    fresh = case.run_stages(klt, pins, work)
    drawing = None
    if route_report is not None and "drawn_layers" in pins:
        stream = (work / setup["options"]["output"]).read_bytes()
        try:
            drawn = geometry.read_drawn(stream, setup["options"]["cell_name"], problem["dbu_nm"])
        except geometry.DrawnError as error:
            raise CaseError(f"composed stream: {error}") from error
        drawing = (problem, placement, drawn, pins["drawn_layers"])
    mismatches = run_mismatches(klt, pins, work, say)
    return problem, placement, fresh, route_report, drawing, mismatches


def record_results(fresh, work, route_report, drawing):
    results = {stage: case.recorded(stage, report) for stage, report in fresh.items()}
    if route_report is not None:
        results["route"] = route_report
    if drawing is not None:
        results["drawn"] = drawing[2]
    # Compose echoes absolute stream paths. Keep the recording independent of the work directory.
    results["compose"]["blocks"] = [
        dict(block, source_path=os.path.relpath(block["source_path"], work))
        for block in results["compose"]["blocks"]
    ]
    return results


def compare_results(case_dir, results):
    return [
        (f"results/{stage}.json", case.differences(case.load_json(case_dir / "results" / f"{stage}.json"), result, ""))
        for stage, result in results.items()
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
        problem, placement, fresh, route_report, drawing, mismatches = regenerate(args.klt, binary, case_dir, work, say)
        for line in case.stage_summary(fresh, show_net_lengths=True):
            say(line)
        misplaced = placement_differences(problem, placement, fresh["compose"])
        problems = stage_problems(fresh, misplaced, route_report, drawing)
        problems.extend(mismatch_problems(mismatches))
        results = record_results(fresh, work, route_report, drawing)
        if mismatches:
            results["lvs-mismatches"] = mismatches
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


def replay(binary, work, problem, route_report, say):
    """Route again in the order the order search ended on, without the search; None without one."""
    search = (route_report or {}).get("order_search")
    if search is None:
        return None
    routing = {key: value for key, value in problem["routing"].items() if key != "max_order_attempts"}
    nets = {net["name"]: net for net in problem["nets"]}
    paired = {name for pair in routing.get("pairs") or [] for name in (pair["a"], pair["b"])}
    order = iter(search["order"])
    permuted = [net if net["name"] in paired else nets[next(order)] for net in problem["nets"]]
    case.write_json(work / "problem.json", dict(problem, nets=permuted, routing=routing))
    return route(binary, work, say)["outcome"]["routes"]


def shift_path(problem, placement, drawn, name):
    """The drawn record with the first path of one net moved ten database units in x and y."""
    net = next(net for net in problem["nets"] if net["name"] == name)
    pins = {geometry.placed_pin(problem, placement, p["block"], p["pin"])[0] for p in net["pins"]}
    paths = list(drawn["paths"])
    index = next(i for i, path in enumerate(paths) if tuple(path["points"][0]) in pins)
    paths[index] = dict(paths[index], points=[[x + 10, y + 10] for x, y in paths[index]["points"]])
    return dict(drawn, paths=paths)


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
        lvs_request = case.load_json(case_dir / "lvs-request.json")
        lvs = case.load_json(case_dir / "results" / "lvs.json")
        recorded_route = case.load_json(case_dir / "results" / "route.json") if routed_case(problem) else None
        with tempfile.TemporaryDirectory(prefix="klt-emit-selftest.") as scratch:
            for name in ("plan.json", "problem.json"):
                shutil.copyfile(case_dir / name, Path(scratch) / name)
            quiet = lambda line: None
            placement = place(binary, Path(scratch), pins.get("seed", DEFAULT_SEED), pins.get("moves", DEFAULT_MOVES), quiet)
            fresh_route = route(binary, Path(scratch), quiet) if recorded_route is not None else None
            replayed = replay(binary, Path(scratch), problem, fresh_route, quiet)
        mismatch_records = case.load_json(case_dir / "results" / "lvs-mismatches.json") if pins.get("lvs_mismatches") else []
        drawn = case.load_json(case_dir / "results" / "drawn.json") if recorded_route is not None and "drawn_layers" in pins else None
    except (CaseError, OSError, ValueError, KeyError) as error:
        print(f"klt-emit: error: {error}", file=sys.stderr)
        return EXIT_USAGE

    messages = placement_differences(problem, placement, committed)
    report(not messages, "a fresh place agrees with every block of the committed gen-compose answer", "\n        ".join(messages))
    if fresh_route is not None:
        differences = case.differences(recorded_route, fresh_route, "", "committed", "fresh")
        report(not differences, "a fresh route report equals the committed one", "\n        ".join(differences))
        pairs = fresh_route["outcome"]["pairs"]
        if replayed is not None:
            report(replayed == fresh_route["outcome"]["routes"], "replaying the unpaired order the search found, without the search, gives the same routes")
        drawing = None
        if drawn is not None:
            drawing = (problem, placement, drawn, pins["drawn_layers"])
            found = route_problems(fresh_route, committed, drawing)
            report(not found, "the recorded drawing covers what the fresh routes ask for and no more", "\n        ".join(found))
            for net in fresh_route["outcome"]["routes"]["nets"]:
                name = net["name"]
                shifted = shift_path(problem, placement, drawn, name)
                found = route_problems(fresh_route, committed, (problem, placement, shifted, pins["drawn_layers"]))
                report(
                    bool(found) and all(message.startswith(f"net {name}:") for message in found),
                    f"route_problems names {name} when one of its paths is shifted, its length and legs unchanged",
                    "\n        ".join(found),
                )
        changes = [("a leg klt did not draw", lambda: case.replaced(committed, "nets.0.legs.0.routed", False))]
        # A case of unpaired nets only has no mirror to judge.
        if (problem.get("routing") or {}).get("pairs"):
            report(any(pair["mirrored"] for pair in pairs), "the router mirrors at least one pair", ", ".join(f"{p['a']}/{p['b']}: {p['mirrored']}" for p in pairs))
            changes.append(("a mirrored pair of unequal length", lambda: case.replaced(committed, "nets.1.route_length_um", committed["nets"][1]["route_length_um"] + 10 * committed["dbu_um"])))
        for what, change in changes:
            found = route_problems(fresh_route, change())
            report(bool(found), f"route_problems names {what}", "\n        ".join(found))
    report(
        lvs_request.get("options", {}).get("anchor_top_level_pins") is True
        and lvs.get("top_level_pin_anchoring", {}).get("enabled") is True
        and lvs.get("status") == "match",
        "the LVS request anchors top-level pins and the recorded layout matches with anchoring enabled",
    )
    if pins.get("lvs_mismatches"):
        status = (lvs.get("body_verification") or {}).get("status")
        report(status == "verified", "the recorded LVS match verifies the bodies", f"body_verification.status {status!r}")
        listed = [{key: record.get(key) for key in ("name", "device", "body")} for record in mismatch_records]
        report(listed == pins["lvs_mismatches"], "a result is recorded for each wrong reference the case lists", json.dumps(listed))
        found = mismatch_problems(mismatch_records)
        report(not found, "every recorded wrong reference fails LVS", "\n        ".join(found))
        netlist = (case_dir / lvs_request["reference"]["netlist"]).read_text(encoding="utf-8")
        for wrong in pins["lvs_mismatches"]:
            changed = [line for line in moved_body(netlist, wrong["device"], wrong["body"]).splitlines() if line not in netlist.splitlines()]
            report(
                len(changed) == 1 and changed[0].split()[0] == wrong["device"] and changed[0].split()[4] == wrong["body"],
                f"{wrong['name']} changes the body of {wrong['device']} and no other line",
                "\n        ".join(changed),
            )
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
    command = commands.add_parser("selftest", help="check the recorded placement and pin-anchored LVS match without klt")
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
