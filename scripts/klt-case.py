#!/usr/bin/env python3
"""Run a committed `klt` case and compare its footprints and recorded results.

`klt` (the `klayout-tools` command) is run only as an external program, never
imported. A case directory holds the requests sent to `klt`, the answers this
repository relies on, and the pins that make them reproducible:

    case.json                  the klt and PDK versions the case is pinned to
    blocks.json                one `klt.gen.request/1` per block, with an `id`
    compose-request.json       the `klt.gen_compose.request/1`
    drc-request.json           the `klt.drc.request/1`
    lvs-request.json           the `klt.lvs.request/1`
    ota5.spice                 the reference netlist the LVS request names
    footprints.json            what the planner reads from the `klt gen` reports
    results/<stage>.json       the recorded gen-compose, drc and lvs answers

Commands
    check     regenerate into a temporary directory and compare it with what
              is committed (the default)
    update    regenerate and rewrite footprints.json and results/
    compare   compare two footprint documents
    selftest  check that compare rejects a changed coordinate and names the
              block, and that a klt build off the pin is refused; needs
              neither klt nor a PDK

Exit codes
    0  every stage passed and the regenerated output equals the committed files
    1  every stage passed, but a regenerated footprint or recorded result
       differs from the committed one
    2  usage or environment error, including a klt build off the pin
    3  klt ran, but a stage failed: an unrouted net, a DRC violation or an
       LVS mismatch (update still records it)
"""

import argparse
import copy
import json
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

EXIT_OK = 0
EXIT_DRIFT = 1
EXIT_USAGE = 2
EXIT_FAILED = 3

DEFAULT_CASE = Path(__file__).resolve().parent.parent / "fixtures" / "five-transistor-ota"
STAGES = {
    "compose": ("gen-compose", "compose-request.json", ("gds_path", "pdk")),
    "drc": ("drc", "drc-request.json", ("file", "portable_paths")),
    "lvs": ("lvs", "lvs-request.json", ("layout", "reference")),
}
COVERAGE_DROPS = ("deck_layers", "deck_scope", "rules_skipped", "unmodeled_notes", "unmodeled_rules")
PROVENANCE_FIELDS = ("klt_version", "klt_git_commit", "klt_reinstall_spec", "klayout_version", "deck", "input")
PDK_FIELDS = ("name", "variant", "version")
BLOCK_FIELDS = (
    "generator",
    "cell_name",
    "device_count",
    "dbu_um",
    "bbox_um",
    "ports",
    "navigable_regions",
    "drc_hints",
    "warnings",
)
FOOTPRINT_SCHEMA = "analog-pcell.footprints/1"
GEN_REQUEST_SCHEMA = "klt.gen.request/1"


class CaseError(Exception):
    """The case cannot be run as pinned."""


def load_json(path):
    try:
        with open(path, encoding="utf-8") as handle:
            return json.load(handle)
    except (OSError, ValueError) as error:
        raise CaseError(f"cannot read {path}: {error}") from error


def write_json(path, document):
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(document, handle, indent=2)
        handle.write("\n")


def pick(source, fields):
    return {field: source[field] for field in fields if field in source}


def without(source, fields):
    return {field: value for field, value in source.items() if field not in fields}


def failure_detail(done):
    for stream in (done.stderr, done.stdout):
        try:
            message = json.loads(stream)["error"]["message"]
            if message:
                return message
        except (ValueError, KeyError, TypeError):
            continue
    lines = [line for line in (done.stderr or done.stdout).splitlines() if line.strip()]
    return lines[-1] if lines else "no output"


def run_klt(klt, arguments, work):
    command = shlex.split(klt) + arguments
    try:
        done = subprocess.run(command, cwd=work, capture_output=True, text=True, check=False)
    except OSError as error:
        raise CaseError(f"cannot run {klt!r}: {error.strerror or error}; pass --klt '<command>'") from error
    label = " ".join(["klt"] + arguments[:1])
    if done.returncode not in (0, 3):
        raise CaseError(f"{label} exited {done.returncode}: {failure_detail(done)}")
    try:
        return json.loads(done.stdout)
    except ValueError as error:
        raise CaseError(f"{label}: stdout is not JSON: {error}") from error


def check_version(report, case):
    running = report.get("version")
    pinned = case["klt_version"]
    if running != pinned or report.get("is_release") is not True:
        raise CaseError(
            f"klt {running!r} is running (is_release={report.get('is_release')!r}), not the pinned "
            f"klayout-tools {pinned}; run with --klt 'uvx --from klayout-tools=={pinned} klt'"
        )
    commit = case.get("klt_git_commit")
    if commit and report.get("git_commit") != commit:
        raise CaseError(f"klt {running} is built from commit {report.get('git_commit')!r}, not the pinned {commit}")
    engine = case.get("klayout_version")
    if engine and report.get("klayout_version") != engine:
        raise CaseError(f"klt {running} runs KLayout {report.get('klayout_version')!r}, not the pinned {engine}")


def report_pdk(report):
    return report.get("pdk") or (report.get("provenance") or {}).get("pdk") or {}


def check_build(report, case, stage, pdk_expected=True):
    provenance = report.get("provenance") or {}
    pdk = report_pdk(report)
    if provenance.get("klt_version") != case["klt_version"]:
        running = provenance.get("klt_version")
        raise CaseError(f"{stage}: the report was written by klt {running!r}, not the pinned {case['klt_version']}")
    if not pdk:
        if pdk_expected:
            raise CaseError(f"{stage}: the report names no PDK")
        return
    if case["pdk_variant"] not in (pdk.get("variant"), pdk.get("name")) or pdk.get("version") != case["pdk_version"]:
        raise CaseError(
            f"{stage}: the report names PDK {pdk.get('variant') or pdk.get('name')!r} {pdk.get('version')!r}, "
            f"not the pinned {case['pdk_variant']} {case['pdk_version']}"
        )


def gen_arguments(request):
    arguments = ["gen", request["generator"]]
    pdk = request.get("pdk") or {}
    if pdk.get("variant"):
        arguments += ["--pdk", pdk["variant"]]
    if pdk.get("root"):
        arguments += ["--pdk-root", pdk["root"]]
    options = request.get("options") or {}
    if options.get("cell_name"):
        arguments += ["--cell-name", options["cell_name"]]
    arguments += ["--params", json.dumps(request.get("params") or {}, sort_keys=True, separators=(",", ":"))]
    arguments += ["-o", options["output"], "--format", "json"]
    return arguments


def footprints_from(requests, reports):
    provenance = reports[0]["provenance"]
    blocks = []
    for request, report in zip(requests, reports):
        block = {"id": request["id"], "params": request.get("params") or {}}
        block.update(pick(report, BLOCK_FIELDS))
        blocks.append(block)
    return {
        "schema": FOOTPRINT_SCHEMA,
        "klt_version": provenance["klt_version"],
        "klt_git_commit": provenance.get("klt_git_commit"),
        "klayout_version": provenance["klayout_version"],
        "pdk": pick(report_pdk(reports[0]), ("variant", "version")),
        "gen_schema_version": reports[0]["schema_version"],
        "blocks": blocks,
    }


def recorded(stage, report):
    record = without(report, STAGES[stage][2])
    provenance = report.get("provenance")
    if isinstance(provenance, dict):
        record["provenance"] = pick(provenance, PROVENANCE_FIELDS)
        if isinstance(provenance.get("pdk"), dict):
            record["provenance"]["pdk"] = pick(provenance["pdk"], PDK_FIELDS)
    coverage = report.get("coverage")
    if isinstance(coverage, dict):
        record["coverage"] = without(coverage, COVERAGE_DROPS)
    return record


def show(value):
    return json.dumps(value)


def at(path, key):
    return key if not path else f"{path}.{key}"


def differences(expected, actual, path, left="committed", right="regenerated"):
    """One message per difference, in document order, naming the two documents compared."""
    if isinstance(expected, dict) and isinstance(actual, dict):
        messages = []
        for key, value in expected.items():
            if key not in actual:
                messages.append(f"{at(path, key)}: {left}, not {right}")
            else:
                messages.extend(differences(value, actual[key], at(path, key), left, right))
        for key in actual:
            if key not in expected:
                messages.append(f"{at(path, key)}: {right}, not {left}")
        return messages
    if isinstance(expected, list) and isinstance(actual, list):
        messages = []
        for index in range(max(len(expected), len(actual))):
            where = f"{path}[{index}]"
            if index >= len(expected):
                messages.append(f"{where}: {right}, not {left}")
            elif index >= len(actual):
                messages.append(f"{where}: {left}, not {right}")
            else:
                messages.extend(differences(expected[index], actual[index], where, left, right))
        return messages
    if type(expected) is not type(actual) or expected != actual:
        return [f"{path}: {left} {show(expected)}, {right} {show(actual)}"]
    return []


def compare_footprints(expected, actual):
    """Differences between two footprint documents, each naming its block."""
    messages = []
    for key in expected:
        if key != "blocks":
            messages.extend(differences(expected[key], actual.get(key), key))
    for key in actual:
        if key not in expected:
            messages.append(f"{key}: regenerated, not committed")
    committed = {block["id"]: block for block in expected.get("blocks", [])}
    regenerated = {block["id"]: block for block in actual.get("blocks", [])}
    for identifier, block in committed.items():
        if identifier not in regenerated:
            messages.append(f"block '{identifier}': committed, not regenerated")
            continue
        messages.extend(differences(block, regenerated[identifier], f"block '{identifier}'"))
    for identifier in regenerated:
        if identifier not in committed:
            messages.append(f"block '{identifier}': regenerated, not committed")
    order = [[block["id"] for block in expected.get("blocks", [])], [block["id"] for block in actual.get("blocks", [])]]
    if order[0] != order[1]:
        messages.append(f"blocks: committed order {order[0]}, regenerated order {order[1]}")
    return messages


def box(bbox):
    return f"({bbox['x0']:g}, {bbox['y0']:g}) to ({bbox['x1']:g}, {bbox['y1']:g}) um"


def count(value):
    return len(value) if isinstance(value, (list, dict)) else value


def stage_problems(results):
    compose, drc, lvs = (results[name] for name in STAGES)
    problems = []
    unrouted = compose.get("unrouted_nets") or []
    if unrouted:
        reasons = [
            f"  {leg.get('reason')}"
            for net in compose.get("nets") or []
            if net.get("net") in unrouted
            for leg in net.get("legs") or []
            if not leg.get("routed") and leg.get("reason")
        ]
        problems.append(f"klt gen-compose left {len(unrouted)} net(s) unrouted: {', '.join(unrouted)}")
        problems.extend(dict.fromkeys(reasons))
    return problems + verification_problems(drc, lvs)


def verification_problems(drc, lvs):
    problems = []
    if drc.get("status") != "clean":
        counts = ", ".join(f"{rule} x{total}" for rule, total in sorted((drc.get("rule_counts") or {}).items()))
        problems.append(
            f"klt drc status is {drc.get('status')!r} with {drc.get('violation_count')} violation(s): "
            f"{counts or 'none listed'}"
        )
    if lvs.get("status") != "match":
        errors = lvs.get("category_error_counts") or {}
        counts = ", ".join(f"{rule} x{total}" for rule, total in sorted(errors.items()))
        problems.append(
            f"klt lvs status is {lvs.get('status')!r} with {lvs.get('error_count')} error(s): "
            f"{counts or 'none listed'}"
        )
    return problems


def stage_summary(results, *, show_net_lengths=False):
    compose, drc, lvs = (results[name] for name in STAGES)
    nets = compose.get("nets") or []
    unrouted = len(compose.get("unrouted_nets") or [])
    lines = [
        (
            f"klt gen-compose: {len(nets) - unrouted} of {len(nets)} nets routed, "
            f"{len(compose.get('warnings') or [])} warning(s), cell bbox {box(compose['bbox_um'])}"
        )
    ]
    if show_net_lengths:
        for net in nets:
            lines.append(f"  net {net['net']}: {net.get('status')}, {net.get('route_length_um')} um")
    for warning in compose.get("warnings") or []:
        lines.append(f"  warning: {warning}")
    coverage = drc.get("coverage") or {}
    lines.append(
        f"klt drc: {drc.get('status')}, {drc.get('violation_count')} violation(s), "
        f"{count(coverage.get('checked'))} rule(s) checked, {count(coverage.get('inapplicable'))} inapplicable"
    )
    for violation in drc.get("violations") or []:
        lines.append(f"  violation: {violation.get('rule')}: {violation.get('message') or show(violation)}")
    counts = lvs.get("counts") or {}
    tally = ", ".join(f"{kind} {part.get('matched')}/{part.get('layout')}" for kind, part in counts.items())
    warnings = {}
    for mismatch in lvs.get("mismatches") or []:
        if mismatch.get("severity") == "warning":
            warnings[mismatch.get("category")] = warnings.get(mismatch.get("category"), 0) + 1
    summary = ", ".join(f"{category} x{total}" for category, total in sorted(warnings.items()))
    lines.append(
        f"klt lvs: {lvs.get('status')}, {tally}, {sum(warnings.values())} warning(s)"
        + (f": {summary}" if summary else "")
    )
    for mismatch in lvs.get("mismatches") or []:
        if mismatch.get("severity") != "warning":
            lines.append(f"  {mismatch.get('severity')} {mismatch.get('category')}: {mismatch.get('description')}")
    return lines


def copy_lvs_reference(case_dir, work):
    lvs_request = load_json(case_dir / "lvs-request.json")
    netlist = Path(lvs_request.get("reference", {}).get("netlist") or "")
    if not netlist.name or netlist.name != str(netlist):
        raise CaseError(f"lvs-request.json: reference.netlist {str(netlist)!r} must name a file beside the request")
    try:
        shutil.copyfile(case_dir / netlist, work / netlist)
    except OSError as error:
        raise CaseError(f"cannot copy LVS reference {netlist}: {error}") from error


def run_stages(klt, pins, work):
    results = {}
    for stage, (verb, request_file, _) in STAGES.items():
        report = run_klt(klt, [verb, request_file, "--format", "json"], work)
        check_build(report, pins, f"klt {verb}", pdk_expected=stage != "lvs")
        results[stage] = report
    return results


def regenerate(klt, case_dir, work, say):
    case = load_json(case_dir / "case.json")
    if not klt:
        klt = f"uvx --from klayout-tools=={case['klt_version']} klt"
    say(f"klt: {klt}")
    version = run_klt(klt, ["version", "--format", "json"], work)
    check_version(version, case)
    say(
        f"klt version: {version['version']}, commit {version.get('git_commit')}, "
        f"KLayout {version.get('klayout_version')}; pinned to klayout-tools {case['klt_version']}"
    )
    say(f"PDK: {case['pdk_variant']}, {case['pdk_version']}")
    requests = load_json(case_dir / "blocks.json")
    for request in requests:
        if request.get("schema") != GEN_REQUEST_SCHEMA:
            raise CaseError(
                f"blocks.json: {request.get('id')!r} declares {request.get('schema')!r}, not {GEN_REQUEST_SCHEMA}"
            )
    identifiers = [request.get("id") for request in requests]
    if not all(identifiers) or len(set(identifiers)) != len(identifiers):
        raise CaseError("blocks.json: every block needs an id, and no two blocks share one")
    copy_lvs_reference(case_dir, work)
    for _, request_file, _ in STAGES.values():
        shutil.copyfile(case_dir / request_file, work / request_file)
    reports = []
    for request in requests:
        report = run_klt(klt, gen_arguments(request), work)
        check_build(report, case, f"klt gen {request['id']}")
        write_json(work / f"{request['id']}.json", report)
        say(
            f"klt gen {request['id']}: {request['generator']}, bbox {box(report['bbox_um'])}, "
            f"{len(report.get('ports') or [])} ports"
        )
        for warning in report.get("warnings") or []:
            say(f"  warning: {warning}")
        reports.append(report)
    return requests, reports, run_stages(klt, case, work)


def verdict(differences_found, problems, label):
    for name, messages in differences_found:
        print(f"{name}: {'ok' if not messages else 'FAIL'}")
        for message in messages:
            print(f"  {message}")
    for problem in problems:
        print(f"stage: FAIL {problem}")
    count = sum(len(messages) for _, messages in differences_found)
    if problems:
        print(f"FAIL ({len(problems)} failed stage(s), {count} difference(s) from the committed files)")
        return EXIT_FAILED
    if count:
        print(f"FAIL ({count} difference(s) from the committed files)")
        return EXIT_DRIFT
    print(f"PASS ({label})")
    return EXIT_OK


def compare_results(case_dir, fresh):
    found = []
    for stage in STAGES:
        committed = load_json(case_dir / "results" / f"{stage}.json")
        found.append((f"results/{stage}.json", differences(committed, recorded(stage, fresh[stage]), "")))
    return found


def command_check(args, update):
    case_dir = Path(args.case)
    temporary = None if args.work_dir else tempfile.mkdtemp(prefix="klt-case.")
    work = Path(args.work_dir) if args.work_dir else Path(temporary)
    work.mkdir(parents=True, exist_ok=True)
    try:
        requests, reports, fresh = regenerate(args.klt, case_dir, work, print)
        for line in stage_summary(fresh):
            print(line)
        problems = stage_problems(fresh)
        footprints = footprints_from(requests, reports)
        if update:
            write_json(case_dir / "footprints.json", footprints)
            for stage in STAGES:
                write_json(case_dir / "results" / f"{stage}.json", recorded(stage, fresh[stage]))
            print(f"wrote {case_dir / 'footprints.json'} and results/")
        found = [("footprints.json", compare_footprints(load_json(case_dir / "footprints.json"), footprints))]
        found.extend(compare_results(case_dir, fresh))
        return verdict(found, problems, "regenerated output equals the committed files")
    except CaseError as error:
        sys.stdout.flush()
        print(f"klt-case: error: {error}", file=sys.stderr)
        return EXIT_USAGE
    finally:
        if temporary:
            shutil.rmtree(temporary, ignore_errors=True)


def command_compare(args):
    try:
        expected = load_json(args.committed)
        actual = load_json(args.regenerated)
    except CaseError as error:
        print(f"klt-case: error: {error}", file=sys.stderr)
        return EXIT_USAGE
    messages = compare_footprints(expected, actual)
    if messages:
        print(f"FAIL ({len(messages)} difference(s))")
        for message in messages:
            print(f"  {message}")
        return EXIT_DRIFT
    print("PASS (the footprint documents are equal)")
    return EXIT_OK


def replaced(document, path, value):
    out = copy.deepcopy(document)
    target = out
    keys = path.split(".")
    for key in keys[:-1]:
        target = target[int(key)] if isinstance(target, list) else target[key]
    if isinstance(target, list):
        target[int(keys[-1])] = value
    else:
        target[keys[-1]] = value
    return out


def coordinate_changes(document):
    for index, block in enumerate(document["blocks"]):
        base = f"blocks.{index}"
        for axis in ("x0", "y0", "x1", "y1"):
            path = f"{base}.bbox_um.{axis}"
            moved = replaced(document, path, block["bbox_um"][axis] + block["dbu_um"])
            yield f"{block['id']}: bbox_um.{axis} by one database unit", moved, block["id"], f"bbox_um.{axis}"
        for port_index, port in enumerate(block["ports"]):
            for field in ("x_um", "y_um"):
                path = f"{base}.ports.{port_index}.{field}"
                yield (
                    f"{block['id']}: {port['name']} {field} by one database unit",
                    replaced(document, path, port[field] + block["dbu_um"]),
                    block["id"],
                    f"ports[{port_index}].{field}",
                )


def other_changes(document):
    first = document["blocks"][0]
    last = document["blocks"][-1]
    port = first["ports"][0]
    yield "ports[0].width_um", replaced(document, "blocks.0.ports.0.width_um", port["width_um"] + first["dbu_um"])
    yield "ports[0].direction_deg", replaced(
        document, "blocks.0.ports.0.direction_deg", port["direction_deg"] % 360 + 90
    )
    yield "ports[0].name", replaced(document, "blocks.0.ports.0.name", port["name"] + "X")
    yield "ports[0].layer.layer", replaced(document, "blocks.0.ports.0.layer.layer", port["layer"]["layer"] + 1)
    yield "ports[0].layer.datatype", replaced(
        document, "blocks.0.ports.0.layer.datatype", port["layer"]["datatype"] + 1
    )
    first_swapped = replaced(document, "blocks.0.ports.0", last["ports"][0])
    swapped = replaced(first_swapped, "blocks.0.ports.1", port)
    yield "ports in another order", swapped
    yield "a port removed", replaced(document, "blocks.0.ports", first["ports"][1:])
    yield "a port added", replaced(document, "blocks.0.ports", first["ports"] + [last["ports"][-1]])
    yield "dbu_um", replaced(document, "blocks.0.dbu_um", first["dbu_um"] * 2)
    yield "device_count", replaced(document, "blocks.0.device_count", first["device_count"] + 1)
    yield "generator", replaced(document, "blocks.0.generator", "guard_ring")
    yield "cell_name", replaced(document, "blocks.0.cell_name", "other")
    yield "params.w_um", replaced(document, "blocks.0.params.w_um", 2.0)
    region = [{"x0_um": 0.0, "y0_um": 0.0, "x1_um": 1.0, "y1_um": 1.0}]
    yield "navigable_regions", replaced(document, "blocks.0.navigable_regions", region)
    spacing = first["drc_hints"]["min_spacing_um"]
    yield "drc_hints.min_spacing_um", replaced(document, "blocks.0.drc_hints.min_spacing_um", spacing + 0.1)
    yield "drc_hints.matched_group_id", replaced(document, "blocks.0.drc_hints.matched_group_id", "other")
    yield "warnings", replaced(document, "blocks.0.warnings", ["other"])
    yield "a block removed", replaced(document, "blocks", document["blocks"][1:])
    yield "a block added", replaced(document, "blocks", document["blocks"] + [last])
    yield "blocks in another order", replaced(document, "blocks", list(reversed(document["blocks"])))
    yield "a block id", replaced(replaced(document, "blocks.0", last), "blocks.0.id", "other")
    yield "klt_version", replaced(document, "klt_version", "0.0.1")
    yield "klt_git_commit", replaced(document, "klt_git_commit", "0000000000000000000000000000000000000000")
    yield "klayout_version", replaced(document, "klayout_version", "0.0.0")
    yield "pdk.variant", replaced(document, "pdk.variant", "other")
    yield "pdk.version", replaced(document, "pdk.version", "other")
    yield "gen_schema_version", replaced(document, "gen_schema_version", document["gen_schema_version"] + 1)
    yield "schema", replaced(document, "schema", "analog-pcell.footprints/2")


def fake_klt(directory, name, body):
    path = directory / name
    path.write_text(f"#!/bin/sh\n{body}\n", encoding="utf-8")
    path.chmod(0o755)
    return str(path)


def command_selftest(args):
    case_dir = Path(args.case)
    case = load_json(case_dir / "case.json")
    committed = load_json(case_dir / "footprints.json")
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

    unchanged = compare_footprints(committed, copy.deepcopy(committed))
    report(not unchanged, "an unchanged copy of the committed footprints compares equal", show(unchanged))

    coordinates = 0
    for description, mutated, identifier, needle in coordinate_changes(committed):
        coordinates += 1
        messages = compare_footprints(committed, mutated)
        prefix = f"block '{identifier}'"
        named = [message for message in messages if message.startswith(prefix) and needle in message]
        rejected = bool(messages) and bool(named) and all(message.startswith(prefix) for message in messages)
        report(rejected, f"compare rejects {description} and names the block", show(messages))
    print(f"        {coordinates} single-coordinate changes tried")

    for description, mutated in other_changes(committed):
        messages = compare_footprints(committed, mutated)
        report(bool(messages), f"compare rejects {description}", show(messages))

    script = Path(__file__).resolve()
    first = committed["blocks"][0]
    mutated = replaced(committed, "blocks.0.bbox_um.x0", first["bbox_um"]["x0"] + first["dbu_um"])
    with tempfile.TemporaryDirectory(prefix="klt-case-selftest.") as scratch:
        scratch = Path(scratch)
        write_json(scratch / "mutated.json", mutated)
        write_json(scratch / "copy.json", committed)
        committed_path = str(case_dir / "footprints.json")
        commands = {
            "compare exits 1 and names the block for a changed bounding-box coordinate": (
                [committed_path, str(scratch / "mutated.json")],
                EXIT_DRIFT,
                f"block '{first['id']}'",
            ),
            "compare exits 0 for equal documents": ([committed_path, str(scratch / "copy.json")], EXIT_OK, "PASS"),
        }
        for description, (arguments, status, needle) in commands.items():
            done = subprocess.run(
                [sys.executable, str(script), "compare", *arguments], capture_output=True, text=True, check=False
            )
            report(
                done.returncode == status and needle in done.stdout,
                description,
                f"exit {done.returncode}: {done.stdout}{done.stderr}",
            )

        pinned = {
            "version": case["klt_version"],
            "git_commit": case["klt_git_commit"],
            "is_release": True,
            "klayout_version": case["klayout_version"],
        }
        release = fake_klt(scratch, "pinned", f"echo '{json.dumps(pinned)}'")
        dev = dict(pinned, version=case["klt_version"] + ".dev1", is_release=False)
        builds = (
            ("the pinned release is accepted", release, True, False),
            ("a development build is refused", fake_klt(scratch, "dev", f"echo '{json.dumps(dev)}'"), False, True),
            (
                "another release is refused",
                fake_klt(scratch, "other", f"echo '{json.dumps(dict(pinned, version='0.0.1'))}'"),
                False,
                True,
            ),
            (
                "a build from another commit is refused",
                fake_klt(scratch, "commit", f"echo '{json.dumps(dict(pinned, git_commit='0' * 40))}'"),
                False,
                True,
            ),
            (
                "a build on another KLayout is refused",
                fake_klt(scratch, "engine", f"echo '{json.dumps(dict(pinned, klayout_version='0.0.0'))}'"),
                False,
                True,
            ),
            ("output that is not JSON is refused", fake_klt(scratch, "text", "echo 'klt 0.10.10'"), False, False),
            ("a failing command is refused", fake_klt(scratch, "failing", "exit 7"), False, False),
            ("a missing command is refused", str(scratch / "absent"), False, False),
        )
        for description, klt, accepted, names_pin in builds:
            try:
                check_version(run_klt(klt, ["version", "--format", "json"], scratch), case)
                error = ""
            except CaseError as exception:
                error = str(exception)
            report(accepted == (not error), f"a klt build off the pin: {description}", error)
            if names_pin:
                report(case["klt_version"] in error, f"a klt build off the pin: {description} names the pin", error)

    print(f"{passed} passed, {failures} failed")
    return EXIT_OK if not failures else EXIT_DRIFT


def main(argv):
    parser = argparse.ArgumentParser(
        description="Run a committed klt case and compare its footprints and recorded results."
    )
    commands = parser.add_subparsers(dest="command", required=True)
    for name, help_text in (
        ("check", "regenerate and compare with the committed files"),
        ("update", "regenerate and rewrite the committed files"),
    ):
        command = commands.add_parser(name, help=help_text)
        command.add_argument("--case", default=str(DEFAULT_CASE), help="the case directory")
        command.add_argument(
            "--klt", default="", help="the klt command to run (default: uvx --from klayout-tools==<pin> klt)"
        )
        command.add_argument(
            "--work-dir", default="", help="keep klt's outputs in this directory instead of a temporary one"
        )
    command = commands.add_parser("compare", help="compare two footprint documents")
    command.add_argument("committed")
    command.add_argument("regenerated")
    command = commands.add_parser("selftest", help="exercise compare and the version pin without klt")
    command.add_argument("--case", default=str(DEFAULT_CASE), help="the case directory")
    args = parser.parse_args(argv)
    if args.command == "check":
        return command_check(args, update=False)
    if args.command == "update":
        return command_check(args, update=True)
    if args.command == "compare":
        return command_compare(args)
    return command_selftest(args)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
