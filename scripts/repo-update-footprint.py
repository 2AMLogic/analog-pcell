#!/usr/bin/env python3
"""Bind a tool update to its preview and stage only the paths it selected."""

import argparse
import hashlib
from pathlib import Path
import subprocess


def git(root, *args, **kwargs):
    return subprocess.run(["git", "-C", root, *args], check=True, **kwargs)


def require_clean_index(root):
    try:
        git(root, "diff", "--cached", "--quiet", "--ita-visible-in-index",
            "--ignore-submodules=none", "HEAD", "--")
    except subprocess.CalledProcessError:
        raise SystemExit(f"Cannot stage this update. Inspect the existing index in {root}.")


def nul_list(paths):
    return b"".join(path + b"\0" for path in paths)


PIN_LISTS = (".repo/resync-ignore", ".claude/skills/repo/resync-ignore", ".loom/resync-ignore")


def preview_inputs(root):
    """The revision (first line) and pin list contents a preview depends on."""
    state = git(root, "rev-parse", "HEAD", stdout=subprocess.PIPE).stdout
    for name in PIN_LISTS:
        path = root / name
        digest = hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else "absent"
        state += f"{digest} {name}\n".encode()
    return state


def require_committed_pins(root):
    # A private checkout of HEAD would silently drop an uncommitted or ignored pin.
    dirty = git(root, "status", "--porcelain", "--untracked-files=all", "--ignored", "--",
                *PIN_LISTS, stdout=subprocess.PIPE).stdout
    if dirty:
        raise SystemExit(f"Pin lists in {root} differ from HEAD. Commit or remove the edits, "
                         "then preview again:\n" + dirty.decode(errors="replace"))


def loom_paths(dirty, report):
    # Loom emits its managed paths in porcelain status order, quoting each with
    # Bash printf %q. Match that representation without executing report text.
    # Any missing/changed recipe or unmatched argument leaves the index alone.
    anchor = b"    git status   # confirm only expected resync output is dirty"
    lines = report.split(b"\n")
    if lines.count(anchor) != 1 or lines[-1] == anchor:
        raise SystemExit("Loom withheld its staging recipe or its format changed. Inspect the worktree.")
    recipe = lines[lines.index(anchor) + 1]
    if recipe == b"    (no resync output to commit)":
        return []
    prefix = b"    git --literal-pathspecs add -- "
    if not recipe.startswith(prefix) or recipe == prefix:
        raise SystemExit("Expected Loom's literal path list. Inspect the staging worktree.")

    words = subprocess.run(
        ["bash", "-c", """export LC_ALL=C
while IFS= read -r -d '' path; do printf '%q\\n' "$path"; done"""],
        input=nul_list(dirty), stdout=subprocess.PIPE, check=True,
    ).stdout.splitlines()
    selected = []
    recipe += b" "
    offset = len(prefix)
    for path, word in zip(dirty, words):
        if recipe.startswith(word + b" ", offset):
            selected.append(path)
            offset += len(word) + 1
    if offset != len(recipe):
        raise SystemExit("The managed path list no longer matches this worktree. Inspect it before staging.")
    return selected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["bind", "bind-in-place", "verify",
                                              "snapshot", "stage-direct", "stage-loom"])
    parser.add_argument("checkout", type=Path)
    parser.add_argument("scratch", type=Path)
    args = parser.parse_args()
    inputs = args.scratch / "inputs"
    if args.operation in ("bind", "bind-in-place"):
        if args.operation == "bind":
            require_committed_pins(args.checkout)
        inputs.write_bytes(preview_inputs(args.checkout))
        return
    if args.operation == "verify":
        if not inputs.is_file() or inputs.read_bytes() != preview_inputs(args.checkout):
            raise SystemExit(f"The revision or pin lists in {args.checkout} changed since the "
                             "preview. Nothing was applied. Show a fresh preview first.")
        return
    require_clean_index(args.checkout)
    status = git(
        args.checkout, "status", "--porcelain=v1", "--no-renames", "--untracked-files=all",
        "-z", stdout=subprocess.PIPE,
    ).stdout
    dirty = [record[3:] for record in status.split(b"\0") if record]
    before = args.scratch / "before.z"
    if args.operation == "snapshot":
        with before.open("xb") as snapshot:
            snapshot.write(nul_list(dirty))
        return
    if args.operation == "stage-direct":
        existing = set(before.read_bytes().split(b"\0"))
        paths = [path for path in dirty if path not in existing]
        command = ["--literal-pathspecs", "add", "--pathspec-from-file=-", "--pathspec-file-nul"]
    else:
        paths = loom_paths(dirty, (args.scratch / "apply.log").read_bytes())
        # An allowlisted deletion may now be a directory holding checkout-hook
        # output. Update individual index entries without recursing into it.
        command = ["update-index", "--add", "--remove", "-z", "--stdin"]
    if paths:
        git(args.checkout, *command, input=nul_list(paths))


if __name__ == "__main__":
    main()
