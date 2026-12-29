#!/usr/bin/env python3
"""Bind a tool update to its preview and stage only the paths it selected."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile


def git(root, *args, check=True, **kwargs):
    return subprocess.run(["git", "-C", root, *args], check=check, **kwargs)


def require_clean_index(root):
    try:
        git(root, "diff", "--cached", "--quiet", "--ita-visible-in-index",
            "--ignore-submodules=none", "HEAD", "--")
    except subprocess.CalledProcessError:
        raise SystemExit(f"Cannot stage this update. Inspect the existing index in {root}.")


def nul_list(paths):
    return b"".join(path + b"\0" for path in paths)


# Variables that point Git at one checkout's state. Inherited by a command on
# another checkout they redirect its writes, e.g. into the caller's index.
CHECKOUT_ENV = ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR",
                "GIT_OBJECT_DIRECTORY")


def require_plain_git_env():
    found = [name for name in CHECKOUT_ENV if name in os.environ]
    if found:
        raise SystemExit(f"Unset {', '.join(found)} and start again. It redirects Git in other checkouts.")


PIN_LISTS = (".repo/resync-ignore", ".claude/skills/repo/resync-ignore", ".loom/resync-ignore")


def file_state(path):
    """Hash actual contents and mode, including edits to already-dirty files."""
    try:
        mode = path.lstat().st_mode
    except (FileNotFoundError, NotADirectoryError):
        return None
    if stat.S_ISLNK(mode):
        value = os.readlink(path)
    elif stat.S_ISREG(mode):
        digest = hashlib.sha256()
        with path.open("rb") as stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(chunk)
        value = digest.hexdigest()
    else:
        value = None
    return [mode, value]


def files_digest(root, paths):
    digest = hashlib.sha256()
    for name in sorted(set(paths)):
        state = file_state(root / os.fsdecode(name))
        digest.update(json.dumps([os.fsdecode(name), state]).encode() + b"\n")
    return digest.hexdigest()


def git_paths(root, *args):
    return git(root, "ls-files", "-z", *args, stdout=subprocess.PIPE).stdout.split(b"\0")[:-1]


def checkout_head(root):
    top = Path(git(root, "rev-parse", "--show-toplevel", stdout=subprocess.PIPE).stdout.decode().rstrip("\n"))
    if top.resolve() != root:
        raise SystemExit(f"{root} is not a checkout root.")
    return git(root, "rev-parse", "HEAD", stdout=subprocess.PIPE).stdout.decode().strip()


def receipt_path(tool_root):
    if tool_root == ".loom":
        return ".loom/loom-source-path"
    return f"{tool_root}/.install-local.json"


def local_paths(tool_root):
    paths = [receipt_path(tool_root)]
    if tool_root == ".anvil":
        # Memo/essay scaffold this private document only when it is absent,
        # including its legacy root location. Seed either if already ignored.
        paths.extend([".anvil/voice/VALUES.local.md", "VALUES.local.md"])
    return paths


def checkout_digest(root, tool_root):
    # Include tracked and unignored files even if they were already dirty when
    # the preview ran. Also fingerprint ignored destinations in managed surfaces.
    # Loom's active worktrees, logs and runtime state are outside those surfaces.
    paths = git_paths(root, "--cached", "--others", "--exclude-standard")
    managed = ["AGENTS.md", "CLAUDE.md", ".gitignore", "pyproject.toml", "uv.lock",
               "package.json", "loom.sh", ".github", ".claude/commands", ".claude/skills",
               ".claude/agents", ".claude/settings.json", ".claude/settings.local.json",
               ".claude/README.md", ".claude/biome.jsonc", ".agents", ".repo"]
    if tool_root == ".loom":
        managed += [".loom/hooks", ".loom/scripts", ".loom/roles", ".loom/docs",
                    ".loom/runtimes", ".loom/config.json", ".loom/install-metadata.json",
                    ".loom/manifest.json", ".loom/pricing.json", ".loom/README.md", ".loom/biome.jsonc"]
    else:
        managed.append(tool_root)
    managed.extend(local_paths(tool_root))
    paths += git_paths(root, "--others", "--ignored", "--exclude-standard", "--", *managed)
    return files_digest(root, paths)


def source_state(source, source_mode):
    root = source.resolve(strict=True)
    if not root.is_dir():
        raise SystemExit(f"Source {source} is not a directory.")
    if source_mode == "git":
        head = checkout_head(root)
        if git(root, "status", "--porcelain", "--untracked-files=all", stdout=subprocess.PIPE).stdout:
            raise SystemExit(f"Source clone {root} has local modifications. Show a fresh preview from a clean source.")
        paths = git_paths(root, "--cached", "--others", "--exclude-standard")
    else:
        # Squad's installer reads a built release, which has no git HEAD.
        # Include its actual contents and resolved channel, not just VERSION.
        head = None
        paths = [os.fsencode(path.relative_to(root)) for path in root.rglob("*")]
    return {"root": str(root), "head": head, "digest": files_digest(root, paths)}


def snapshot_path(args):
    return args.scratch.resolve() / "source"


def snapshot_source(args):
    # Preview and apply both read this private copy, so a later update of the
    # shared source cannot change what apply writes.
    snapshot = snapshot_path(args)
    if not any(str(snapshot) in word for word in args.command):
        raise SystemExit(f"The updater command must read its source from {snapshot}.")
    state = source_state(args.source, args.source_mode)
    if args.source_mode != "git":
        shutil.copytree(state["root"], snapshot, symlinks=True)
        return
    subprocess.run(["git", "clone", "--quiet", state["root"], snapshot], check=True)
    git(snapshot, "checkout", "--quiet", "--detach", state["head"])
    # Updaters record the origin URL; keep the source's, not the local path.
    origin = git(state["root"], "config", "--get", "remote.origin.url", check=False, stdout=subprocess.PIPE)
    if origin.returncode:
        git(snapshot, "remote", "remove", "origin")
    else:
        git(snapshot, "remote", "set-url", "origin", origin.stdout.decode().rstrip("\n"))


def relocate(args, inputs):
    """Point the machine-local receipt at the lasting source, not the snapshot."""
    recorded = json.loads(inputs.read_text())
    if not args.apply.is_dir():
        return
    old = str(snapshot_path(args))
    receipt = local_file(args.apply, receipt_path(recorded["tool_root"]))
    if receipt.is_file():
        text = receipt.read_bytes()
        updated = text.replace(os.fsencode(old), os.fsencode(recorded["source"]))
        if updated != text:
            receipt.write_bytes(updated)
    status = git(args.apply, "status", "--porcelain=v1", "--no-renames", "--untracked-files=all",
                 "-z", stdout=subprocess.PIPE).stdout
    names = [os.fsdecode(record[3:]) for record in status.split(b"\0") if record]
    for name in [*names, *recorded["local_files"]]:
        path = args.apply / name
        if path.is_file() and not path.is_symlink() and os.fsencode(old) in path.read_bytes():
            raise SystemExit(f"{path} records the temporary source {old}. Inspect it before landing.")


def preview_checkout(args):
    # Loom creates its own staging checkout using --output (including for a
    # dry run). All other committing shapes share one private checkout for
    # preview and apply, so the installer always has an existing target.
    if args.tool_root == ".loom" and args.kind == "resync":
        return args.checkout
    return args.apply


def preview_inputs(args):
    root = args.checkout
    head = checkout_head(root)
    preview = preview_checkout(args)
    if args.apply != root:
        require_committed_pins(root)
    pins = {name: file_state(root / name) for name in PIN_LISTS}
    local_files = {name: file_state(root / name) for name in local_paths(args.tool_root)}
    if preview != root:
        if checkout_head(preview) != head or any(file_state(preview / name) != value for name, value in pins.items()):
            raise SystemExit("The staging checkout differs from the landing HEAD or pins. Show a fresh preview.")
        ignored = set(git_paths(root, "--others", "--ignored", "--exclude-standard", "--", *local_files))
        if any(file_state(preview / name) != value for name, value in local_files.items()
               if os.fsencode(name) in ignored):
            raise SystemExit("Local tool inputs changed while preparing staging. Show a fresh preview.")
        # A checkout hook's write would be indistinguishable from, or hide, the
        # updater's write to the same file and leave a partial commit.
        if git(preview, "status", "--porcelain", "--untracked-files=all", stdout=subprocess.PIPE).stdout:
            raise SystemExit(f"The staging checkout {preview} has changes before the update "
                             "(a checkout hook?). Inspect it.")
    if preview == root and args.apply != root and args.apply.exists():
        raise SystemExit(f"Loom's output path {args.apply} already exists. Inspect it and show a fresh preview.")
    source = source_state(args.source, args.source_mode)
    snapshot = source_state(snapshot_path(args), args.source_mode)
    compared = "head" if args.source_mode == "git" else "digest"
    if source[compared] != snapshot[compared]:
        raise SystemExit("The source changed since the preview copied it. Show a fresh preview.")
    return {"head": head, "checkout": str(root), "apply": str(args.apply),
            "kind": args.kind, "tool_root": args.tool_root, "command": args.command,
            "source": str(args.source), "source_mode": args.source_mode,
            "source_state": source, "snapshot_state": snapshot,
            "pins": pins, "local_files": local_files,
            "preview_digest": checkout_digest(preview, args.tool_root)}


def local_file(root, name):
    path = root / name
    # Never follow a machine-local file or one of its parents through a symlink.
    if path.resolve() != path or path.is_symlink() or (path.exists() and not path.is_file()):
        raise SystemExit(f"Inspect the non-regular local file at {path} before continuing.")
    return path


def copy_local_file(source, destination):
    destination.parent.mkdir(parents=True, exist_ok=True)
    # A failed copy must leave the prior local file intact. Install a complete
    # temporary file next to it, then verify the replacement.
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as tmp:
        temp = Path(tmp.name)
    try:
        shutil.copy2(source, temp)
        os.replace(temp, destination)
        if file_state(source) != file_state(destination):
            raise SystemExit(f"Local file verification failed for {destination}.")
    finally:
        temp.unlink(missing_ok=True)


def prepare_preview(args):
    root = args.checkout
    head = checkout_head(root)
    if args.apply == root:
        return
    require_committed_pins(root)
    if args.apply.exists() or args.apply.is_symlink():
        raise SystemExit(f"The staging path {args.apply} already exists. Inspect it and use a fresh run.")
    if preview_checkout(args) == root:
        return
    git(root, "worktree", "add", "--quiet", "--detach", args.apply, head)
    for name in local_paths(args.tool_root):
        old = local_file(root, name)
        if not old.exists():
            continue
        if name != receipt_path(args.tool_root) and os.fsencode(name) in git_paths(root, "--cached", "--", name):
            # A tracked legacy document is already in the private checkout.
            continue
        require_ignored(root, name)
        require_ignored(args.apply, name)
        copy_local_file(old, local_file(args.apply, name))


def require_ignored(root, name):
    if git(root, "check-ignore", "-q", "--", name, check=False).returncode:
        raise SystemExit(f"Local file {root / name} must be ignored. Inspect it before continuing.")


def keep_local(args, inputs):
    recorded = json.loads(inputs.read_text())
    root = args.checkout
    if recorded["checkout"] != str(root) or recorded["apply"] != str(args.apply):
        raise SystemExit("The landing or staging checkout differs from the preview. Inspect it before cleanup.")
    ignored = set(git_paths(args.apply, "--others", "--ignored", "--exclude-standard"))
    for name, previous in recorded["local_files"].items():
        path = local_file(args.apply, name)
        if not path.exists():
            continue
        if name != receipt_path(recorded["tool_root"]) and os.fsencode(name) not in ignored:
            # A tracked document has already landed through Git.
            continue
        require_ignored(root, name)
        destination = local_file(root, name)
        current = file_state(destination)
        updated = file_state(path)
        if current != updated:
            if current != previous:
                raise SystemExit(f"Local file {destination} changed since preview. The staging copy remains in {args.apply}.")
            copy_local_file(path, destination)
        if file_state(destination) != updated:
            raise SystemExit(f"Local file verification failed. Keep {args.apply}.")
        ignored.discard(os.fsencode(name))
    # Removing a worktree discards ignored files too. Unknown outputs may be
    # local data or non-relocatable artifacts; let the operator verify their
    # transfer/recreation before allowing cleanup.
    if ignored and not args.local_outputs_verified:
        report = git_paths(args.apply, "--others", "--ignored", "--exclude-standard", "--directory")
        known = {os.fsencode(name) for name in recorded["local_files"]}
        report = "\n".join(os.fsdecode(path) for path in report if path not in known)
        raise SystemExit(f"The update is in {root}; staging is retained at {args.apply}. "
                         "Transfer or recreate required ignored outputs and verify them before cleanup:\n" + report)


def require_committed_pins(root):
    # A private checkout of HEAD would silently drop an uncommitted or ignored pin.
    dirty = git(root, "status", "--porcelain", "--untracked-files=all", "--ignored", "--",
                *PIN_LISTS, stdout=subprocess.PIPE).stdout
    if dirty:
        raise SystemExit(f"Pin lists in {root} differ from HEAD. Commit or remove the edits, "
                         "then show a fresh preview:\n" + dirty.decode(errors="replace"))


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
    parser.add_argument("operation", choices=["bind", "verify", "keep-local",
                                              "relocate", "snapshot", "stage-direct", "stage-loom"])
    parser.add_argument("checkout", type=Path)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--apply", type=Path)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--source-mode", choices=["git", "release"], default="git")
    parser.add_argument("--kind", choices=["resync", "installer"])
    parser.add_argument("--tool-root")
    parser.add_argument("--local-outputs-verified", action="store_true")
    parser.add_argument("--command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    require_plain_git_env()
    args.checkout = args.checkout.resolve()
    inputs = args.scratch / "inputs"
    if args.operation in ("bind", "verify", "keep-local", "relocate"):
        if args.apply is None:
            parser.error("--apply is required")
        args.apply = args.apply.resolve()
    if args.operation in ("bind", "verify"):
        if not all((args.source, args.kind, args.tool_root, args.command)):
            parser.error("--source, --kind, --tool-root and --command are required")
        if Path(args.tool_root).is_absolute() or ".." in Path(args.tool_root).parts:
            parser.error("--tool-root must be relative to the checkout")
        if args.operation == "bind":
            if inputs.exists():
                raise SystemExit("This run already has preview inputs. Use a fresh run.")
            prepare_preview(args)
            snapshot_source(args)
            inputs.write_text(json.dumps(preview_inputs(args)))
        else:
            recorded = json.loads(inputs.read_text()) if inputs.is_file() else None
            if recorded is None or recorded != preview_inputs(args):
                raise SystemExit("The checkout, source, or updater command changed since the preview. "
                                 "Nothing was applied. Show a fresh preview first.")
            print(recorded["head"])
        return
    if args.operation == "keep-local":
        keep_local(args, inputs)
        return
    if args.operation == "relocate":
        relocate(args, inputs)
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
        if inputs.is_file():
            # A tool that unexpectedly leaves its private receipt unignored
            # must not publish that machine-local information in the commit.
            recorded = json.loads(inputs.read_text())
            for name in recorded["local_files"]:
                if os.fsencode(name) in paths:
                    raise SystemExit(f"The installer left {name} unignored. Inspect it before staging.")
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
