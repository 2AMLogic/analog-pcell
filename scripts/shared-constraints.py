#!/usr/bin/env python3
"""Keep the constraints that several placed cases share in one document.

The same circuit can be solved on another process only if its cases differ
in what the process changes: the footprints, the pins, the spacings, the
device sizes and the `klt` setup. The symmetry axes and the nets, in the
order `klt gen-compose` routes them, are one constraint problem, so they are
written once. A process whose blocks draw tap pads also has to tie them, and
those pins exist on no other process, so they are listed per case:

    fixtures/placed-ota.shared.json   `cases`: the case directories that carry
                                      the shared part, relative to the file
                                      `symmetry_axes`, `nets`: the shared
                                      part, as the problem document spells it
                                      `tap_ties`: optional, per case, a list
                                      of `net` and `pins` the case adds: the
                                      pins go after those of the shared net
                                      of that name, and a name no shared net
                                      has is a new net after the shared ones

Each case's `problem.json` still holds a copy, because `analog-pcell place`
and `emit` read one file. This script keeps every copy equal to the shared
document, field by field and in document order.

Commands
    check     compare every case's `problem.json` with the shared document
    update    rewrite the shared part of each `problem.json` that differs
    selftest  check the committed cases, then change a pair, an axis, a net
              and the net order in a copy of one case, and remove a tap tie
              from each tied case, and require `check` to name each one; needs neither the analog-pcell binary, `klt` nor
              a PDK, so it runs in CI

Exit codes
    0  every case carries the shared constraints unchanged
    1  a case differs from the shared document, or a selftest check failed
    2  usage error: the shared document or a case cannot be read, or either
       is malformed
"""

import argparse
import copy
import importlib.util
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SHARED = ROOT / "fixtures" / "placed-ota.shared.json"
SHARED_SCHEMA = "analog-pcell.shared_constraints/1"
PROBLEM_SCHEMA = "analog-pcell.problem/1"
SHARED_FIELDS = ("symmetry_axes", "nets")
LINE_WIDTH = 110


def load_case_module():
    """The helpers of `klt-case.py`, which a hyphen keeps from a plain import."""
    spec = importlib.util.spec_from_file_location("klt_case", Path(__file__).with_name("klt-case.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


case = load_case_module()
CaseError = case.CaseError
EXIT_OK, EXIT_DRIFT, EXIT_USAGE = case.EXIT_OK, case.EXIT_DRIFT, case.EXIT_USAGE


def render(value, indent=0):
    """JSON laid out as the problem documents are: what fits on a line stays on one line."""
    pad = " " * indent

    def fits(one):
        return "\n" not in one and len(pad) + len(one) <= LINE_WIDTH

    if isinstance(value, dict):
        entries = [(json.dumps(key), item) for key, item in value.items()]
        one = "{ " + ", ".join(f"{key}: {render(item)}" for key, item in entries) + " }" if entries else "{}"
        if fits(one):
            return one
        inner = " " * (indent + 2)
        body = "".join(f"{inner}{key}: {render(item, indent + 2)},\n" for key, item in entries)
        return "{\n" + body[:-2] + "\n" + pad + "}"
    if isinstance(value, list):
        items = [render(item, indent + 2) for item in value]
        one = "[" + ", ".join(items) + "]" if items else "[]"
        if fits(one):
            return one
        inner = " " * (indent + 2)
        body = "".join(f"{inner}{item},\n" for item in items)
        return "[\n" + body[:-2] + "\n" + pad + "]"
    return json.dumps(value)


def schema_of(document):
    return document.get("schema") if isinstance(document, dict) else None


def load_shared(path):
    """The shared document and, per case it names, its name, directory and problem."""
    shared = case.load_json(path)
    if schema_of(shared) != SHARED_SCHEMA:
        raise CaseError(f"{path}: schema {schema_of(shared)!r}, not {SHARED_SCHEMA}")
    for field in ("cases",) + SHARED_FIELDS:
        if field not in shared:
            raise CaseError(f"{path}: no {field}")
    names = shared["cases"]
    if not isinstance(names, list) or not names or len(set(names)) != len(names):
        raise CaseError(f"{path}: cases must list each case directory once, relative to {path.name}")
    problems = []
    for name in names:
        directory = path.parent / name
        problem = case.load_json(directory / "problem.json")
        if schema_of(problem) != PROBLEM_SCHEMA:
            raise CaseError(f"{directory / 'problem.json'}: schema {schema_of(problem)!r}, not {PROBLEM_SCHEMA}")
        problems.append((name, directory, problem))
    check_ties(path, shared)
    return shared, problems


def check_ties(path, shared):
    ties = shared.get("tap_ties", {})
    if not isinstance(ties, dict):
        raise CaseError(f"{path}: tap_ties must map a case to its list of ties")
    for name, entries in ties.items():
        if name not in shared["cases"]:
            raise CaseError(f"{path}: tap_ties names {name!r}, which is not in cases")
        well_formed = isinstance(entries, list) and all(
            isinstance(entry, dict) and set(entry) == {"net", "pins"} and isinstance(entry["pins"], list)
            for entry in entries
        )
        if not well_formed:
            raise CaseError(f"{path}: tap_ties.{name} must be a list of objects with `net` and `pins`")


def expected_for(shared, name):
    """What one case's problem must carry: the shared part plus the case's tap ties."""
    expected = {field: copy.deepcopy(shared[field]) for field in SHARED_FIELDS}
    for tie in shared.get("tap_ties", {}).get(name, []):
        net = next((net for net in expected["nets"] if net["name"] == tie["net"]), None)
        if net is None:
            net = {"name": tie["net"], "pins": []}
            expected["nets"].append(net)
        net["pins"].extend(copy.deepcopy(tie["pins"]))
    return expected


def case_differences(expected, problem):
    """How one problem's shared part differs from what it must carry, in document order."""
    return [
        message
        for field in SHARED_FIELDS
        for message in case.differences(expected[field], problem.get(field), field, "shared", "case")
    ]


def shared_into(expected, problem):
    """The problem with its shared part replaced by the expected one."""
    return dict(problem, **copy.deepcopy(expected))


def report(found):
    for name, messages in found:
        print(f"{name}: {'ok' if not messages else 'FAIL'}")
        for message in messages:
            print(f"  {message}")
    count = sum(len(messages) for _, messages in found)
    if count:
        print(f"FAIL ({count} difference(s) from the shared constraints)")
        return EXIT_DRIFT
    print("PASS (every case carries the shared constraints)")
    return EXIT_OK


def command_check(args, update):
    try:
        shared, problems = load_shared(Path(args.shared))
    except CaseError as error:
        print(f"shared-constraints: error: {error}", file=sys.stderr)
        return EXIT_USAGE
    found = []
    for name, directory, problem in problems:
        expected = expected_for(shared, name)
        messages = case_differences(expected, problem)
        if update and messages:
            path = directory / "problem.json"
            path.write_text(render(shared_into(expected, problem)) + "\n", encoding="utf-8")
            print(f"wrote {path}")
            messages = []
        found.append((name, messages))
    return report(found)


def mutations(problem):
    """Each change to the shared part of one case that `check` must name, with a path it names."""
    axes, nets = problem["symmetry_axes"], problem["nets"]
    pair = copy.deepcopy(problem)
    pair["symmetry_axes"][0]["pairs"][0]["b"] = axes[0]["pairs"][0]["a"]
    yield "a pair", pair, "symmetry_axes[0].pairs[0].b"
    axis = copy.deepcopy(problem)
    axis["symmetry_axes"][0]["axis"] = "vertical" if axes[0]["axis"] == "horizontal" else "horizontal"
    yield "an axis", axis, "symmetry_axes[0].axis"
    net = copy.deepcopy(problem)
    net["nets"][0]["pins"][0]["pin"] += "X"
    yield "a net", net, "nets[0].pins[0].pin"
    order = copy.deepcopy(problem)
    order["nets"].reverse()
    yield "the net order", order, "nets[0].name"
    added = copy.deepcopy(problem)
    added["nets"].append({"name": "OTHER", "pins": added["nets"][0]["pins"]})
    yield "a net added", added, f"nets[{len(nets)}]"
    if axes[0].get("self_symmetric"):
        removed = copy.deepcopy(problem)
        removed["symmetry_axes"][0]["self_symmetric"] = []
        yield "a self-symmetric block removed", removed, "symmetry_axes[0].self_symmetric[0]"


def command_selftest(args):
    failures = 0
    passed = 0
    script = Path(__file__).resolve()

    def report(ok, description, detail=""):
        nonlocal failures, passed
        if ok:
            passed += 1
            print(f"ok      {description}")
        else:
            failures += 1
            print(f"FAILED  {description}" + (f"\n        {detail}" if detail else ""), file=sys.stderr)

    def run(command, shared):
        done = subprocess.run([sys.executable, str(script), command, "--shared", str(shared)], capture_output=True, text=True, check=False)
        return done.returncode, done.stdout + done.stderr

    try:
        shared_path = Path(args.shared).resolve()
        shared, problems = load_shared(shared_path)
    except CaseError as error:
        print(f"shared-constraints: error: {error}", file=sys.stderr)
        return EXIT_USAGE
    names = [name for name, _, _ in problems]
    status, output = run("check", shared_path)
    report(status == EXIT_OK and "PASS" in output, f"the committed cases {', '.join(names)} carry the shared constraints", output)

    with tempfile.TemporaryDirectory(prefix="shared-constraints.") as scratch:
        scratch = Path(scratch)
        copy_shared = scratch / shared_path.name
        shutil.copyfile(shared_path, copy_shared)
        for _, directory, _ in problems:
            shutil.copytree(directory, scratch / directory.name)
        pristine = {name: (scratch / name / "problem.json").read_bytes() for name in names}
        status, output = run("update", copy_shared)
        unchanged = {name: (scratch / name / "problem.json").read_bytes() for name in names}
        report(
            status == EXIT_OK and unchanged == pristine and "wrote" not in output,
            "update writes nothing when no case differs",
            output,
        )
        first = names[0]
        others = names[1:]
        original = problems[0][2]
        path = scratch / first / "problem.json"
        for description, mutated, needle in mutations(original):
            path.write_text(json.dumps(mutated, indent=2) + "\n", encoding="utf-8")
            status, output = run("check", copy_shared)
            lines = output.splitlines()
            report(
                status == EXIT_DRIFT
                and [line for line in lines if line.startswith(f"{first}: ")] == [f"{first}: FAIL"]
                and all(f"{other}: ok" in lines for other in others)
                and needle in output,
                f"check names {description} changed in {first} alone"
                + (f", and still passes {', '.join(others)}" if others else ""),
                output,
            )
            status, output = run("update", copy_shared)
            report(
                status == EXIT_OK and json.loads(path.read_text()) == original and f"wrote {path}" in output,
                f"update restores the shared part of {first} and leaves the rest",
                output,
            )
            written = path.read_bytes()
            status, output = run("update", copy_shared)
            report(status == EXIT_OK and path.read_bytes() == written, f"a second update leaves {first} as it is", output)

        for name, _, problem in problems:
            if name not in shared.get("tap_ties", {}):
                continue
            path = scratch / name / "problem.json"
            removed = copy.deepcopy(problem)
            last = len(removed["nets"]) - 1
            removed["nets"][last]["pins"].pop()
            path.write_text(json.dumps(removed, indent=2) + "\n", encoding="utf-8")
            status, output = run("check", copy_shared)
            needle = f"nets[{last}].pins[{len(removed['nets'][last]['pins'])}]"
            report(
                status == EXIT_DRIFT and f"{name}: FAIL" in output.splitlines() and needle in output,
                f"check names a tap tie removed from {name}",
                output,
            )
            status, output = run("update", copy_shared)
            report(status == EXIT_OK and json.loads(path.read_text()) == problem, f"update restores the tap ties of {name}", output)

        copy_shared.write_text(json.dumps(dict(shared, tap_ties={"absent": []}), indent=2) + "\n", encoding="utf-8")
        status, output = run("check", copy_shared)
        report(status == EXIT_USAGE and "absent" in output, "tap ties for a case that is not listed are refused", output)

        copy_shared.write_text(json.dumps(dict(shared, schema="analog-pcell.shared_constraints/2"), indent=2) + "\n", encoding="utf-8")
        status, output = run("check", copy_shared)
        report(status == EXIT_USAGE and SHARED_SCHEMA in output, "a shared document of another schema is refused", output)
        copy_shared.write_text(json.dumps(dict(shared, cases=names + ["absent"]), indent=2) + "\n", encoding="utf-8")
        status, output = run("check", copy_shared)
        report(status == EXIT_USAGE and "absent" in output, "a case without a problem document is refused", output)

    print(f"{passed} passed, {failures} failed")
    return EXIT_OK if not failures else EXIT_DRIFT


def main(argv):
    parser = argparse.ArgumentParser(description="Keep the constraints several placed cases share in one document.")
    commands = parser.add_subparsers(dest="command", required=True)
    for name, help_text in (
        ("check", "compare every case's problem.json with the shared document"),
        ("update", "rewrite the shared part of each problem.json that differs"),
        ("selftest", "check the committed cases, and that check names each kind of drift; needs no binary, klt or PDK"),
    ):
        command = commands.add_parser(name, help=help_text)
        command.add_argument("--shared", default=str(DEFAULT_SHARED), help="the shared constraints document")
    args = parser.parse_args(argv)
    if args.command == "check":
        return command_check(args, update=False)
    if args.command == "update":
        return command_check(args, update=True)
    return command_selftest(args)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
