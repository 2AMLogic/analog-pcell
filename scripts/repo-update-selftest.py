#!/usr/bin/env python3
"""Exercise the installed Bash wiring and both runtime copies of the update recipe."""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest

ROOT = Path(__file__).resolve().parents[1]
HELPER = ROOT / "scripts/repo-update-footprint.py"


def block(name, marker):
    relative = Path("skills/repo/references") / f"update-tools-{name}.md"
    guide = (ROOT / ".claude" / relative).read_text()
    if guide != (ROOT / ".agents" / relative).read_text():
        raise AssertionError(f"Installed {name} references disagree")
    matches = [textwrap.dedent(body) for body in re.findall(r"```bash\n(.*?)\n *```", guide, re.S)
               if marker in body]
    if len(matches) != 1:
        raise AssertionError(f"Expected one {name} block containing {marker!r}")
    return matches[0]


class UpdateTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.tmp = Path(scratch.name)
        self.repo = self.tmp / "test repo"
        self.repo.mkdir()
        self.env = {"PATH": os.environ["PATH"], "HOME": str(self.tmp), "TMPDIR": str(self.tmp),
                    "LAND": str(self.repo), "LC_ALL": "C"}
        self.git("init", "-q")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@localhost",
                 "commit", "--allow-empty", "-qm", "initial")

    def run_cmd(self, command, check=True, **kwargs):
        return subprocess.run(command, cwd=self.repo, env=self.env, capture_output=True,
                              text=True, check=check, **kwargs)

    def git(self, *args):
        return self.run_cmd(["git", *args]).stdout

    def stage(self, operation, check=True):
        if operation == "snapshot":
            return self.run_cmd([sys.executable, HELPER, operation, self.repo, self.tmp], check=check)
        self.env.update(APPLY=str(self.repo), UPDATE_RUN=str(self.tmp), FOOTPRINT=str(HELPER))
        self.env["LAND"] = str(self.repo if operation == "stage-direct" else self.tmp)
        return self.run_cmd(["bash", "-c", block("landing", "stage-loom")], check=check)

    def test_registered_cloud_guard(self):
        # The registered launcher resolves the primary git checkout. An independent
        # fixture therefore tests this tree even when the suite runs from a worktree.
        for rel in [".loom/hooks", ".loom/scripts/lib", ".claude/skills/repo/hooks"]:
            shutil.copytree(ROOT / rel, self.repo / rel)
        for rel in [".loom/config.json", ".claude/settings.json"]:
            shutil.copy2(ROOT / rel, self.repo / rel)
        settings = json.loads((self.repo / ".claude/settings.json").read_text())
        commands = [hook["command"] for entry in settings["hooks"]["PreToolUse"]
                    if entry["matcher"] == "Bash" for hook in entry["hooks"]]
        self.env["CLAUDE_PROJECT_DIR"] = str(self.repo)
        # Run the configured default and also cover installations without the daemon.
        for engine in ["rust", "bash"]:
            self.env["REPO_GUARD_ENGINE"] = engine
            for cmd, deletion in [("az group delete --name fixture --yes", True),
                                  ("gcloud compute instances delete fixture", True),
                                  ("gcloud compute instances list", False)]:
                with self.subTest(engine=engine, cmd=cmd):
                    event = json.dumps({"hook_event_name": "PreToolUse", "tool_name": "Bash",
                                        "tool_input": {"command": cmd}, "cwd": str(self.repo)})
                    decisions = []
                    for hook in commands:
                        result = self.run_cmd(["bash", "-c", hook], input=event)
                        if result.stdout.strip():
                            decisions.append(json.loads(result.stdout)["hookSpecificOutput"])
                    denied = [d for d in decisions if d.get("permissionDecision") == "deny"]
                    if deletion:
                        self.assertTrue(any("cloud" in d["permissionDecisionReason"].lower()
                                            for d in denied), decisions)
                    else:
                        self.assertFalse(denied, decisions)

    def test_exit_75_checks_staged_guards(self):
        self.env.update(APPLY=str(self.tmp / "staged"), UPDATE_RUN=str(self.tmp))
        apply_block = block("update", "check-guards-installed.sh")
        checker = Path(self.env["APPLY"]) / ".loom/scripts/check-guards-installed.sh"
        checker.parent.mkdir(parents=True)
        checker.write_text('#!/bin/sh\n[ "$1" = --root ] && [ "$2" = "$APPLY" ] && '
                           '[ "$3" = --quiet ] && exit "$GUARD_RC"\nexit 9\n')
        checker.chmod(0o755)
        for apply_rc, guard_rc, lands in [(75, 2, False), (75, 0, True), (0, 2, True), (3, 0, False)]:
            with self.subTest(apply_rc=apply_rc, guard_rc=guard_rc):
                self.env.update(GUARD_RC=str(guard_rc), APPLY_RC=str(apply_rc))
                code = 'resync() { return "$APPLY_RC"; }; RESYNC=(resync)\n' + apply_block
                result = self.run_cmd(["bash", "-c", code + '\necho LANDING'], check=False)
                self.assertEqual(result.returncode == 0, lands, result.stderr)
                self.assertEqual("LANDING" in result.stdout, lands)

    def test_direct_snapshot_excludes_preexisting_paths(self):
        (self.repo / "existing").write_text("local data")
        self.stage("snapshot")
        (self.repo / "[new file]").touch()
        self.stage("stage-direct")
        self.assertEqual(self.git("diff", "--cached", "--name-only"), "[new file]\n")

    def test_dirty_index_keeps_its_original_blob(self):
        target = self.repo / "local"
        target.write_text("index version")
        self.git("add", "local")
        target.write_text("working version")
        for mode in ["snapshot", "stage-direct", "stage-loom"]:
            result = self.stage(mode, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("existing index", result.stderr)
            self.assertEqual(self.git("show", ":local"), "index version")
            self.assertEqual(target.read_text(), "working version")

    def test_only_resync_paths_are_staged(self):
        retired = self.repo / "retired"
        retired.touch()
        self.git("add", "retired")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@localhost",
                 "commit", "-qm", "tracked file")
        retired.unlink()
        retired.mkdir()
        (retired / "checkout-note").touch()
        created = ["managed [a]", "managed\nfile"]
        for name in [*created, "managed a", "checkout-hook.txt"]:
            (self.repo / name).touch()
        # Exercise the caller's actual printf %q recipe, including its ordering.
        script = (ROOT / ".loom/scripts/resync-installed.sh").read_text()
        funcs = [re.search(rf"^{name}\(\) \{{.*?^\}}$", script, re.M | re.S).group()
                 for name in ["_resync_stage_command", "print_output_mode_next_steps"]]
        fixture = """
OUTPUT_DIR=$LAND STAGING_WORKTREE_CREATED=1 DRY_RUN=0 N_FAILED=0 N_BLOCKED=0
RESYNC_FOREIGN_DIRT=1 RESYNC_DIRT_PATHS=("$@")
collect_resync_dirt() { :; }
consumer_checkout_git() { git -C "$@"; }
note() { echo "$*"; }
warn() { echo "$*" >&2; }
print_output_mode_next_steps
"""
        # Status reports tracked changes first, then untracked files in byte order.
        managed = ["retired", *sorted(created)]
        report = self.run_cmd(["bash", "-c", "\n".join(funcs) + fixture, "fixture",
                               *managed]).stdout
        (self.tmp / "apply.log").write_text(report)
        self.stage("stage-loom")
        selected = self.git("diff", "--cached", "--no-renames", "--name-only", "-z").split("\0")[:-1]
        self.assertEqual(selected, sorted(managed))

    def test_withheld_recipe_preserves_clean_index(self):
        (self.repo / "local").touch()
        (self.tmp / "apply.log").write_text("Commit recipe withheld. Inspect the checkout.\n")
        result = self.stage("stage-loom", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.git("diff", "--cached", "--name-only"), "")

    def test_interleaved_previews_stay_private(self):
        setup = block("update", "mktemp -d").replace("<tool-root>", ".loom")
        preview = block("update", " > dryrun.log").replace("<source>", '"$SOURCE"')
        candidates = block("update", "> candidates.txt")
        source = self.tmp / "source"
        self.git("clone", "-q", str(self.repo), str(source))
        self.env.update(SOURCE=str(source), LAND_SHAPE="tooling")
        resync = self.repo / ".loom/scripts/resync-installed.sh"
        resync.parent.mkdir(parents=True)
        resync.write_text('#!/bin/sh\nprintf "  would update %s\\n" "$CANDIDATE"\nexit 2\n')
        resync.chmod(0o755)
        captures = []
        for name in ["run A", "run B"]:
            self.env["CANDIDATE"] = name
            code = setup + "\n" + preview + '\nprintf "%s\\n" "$UPDATE_RUN"'
            run_dir = Path(self.run_cmd(["bash", "-c", code]).stdout.splitlines()[-1])
            self.assertEqual(run_dir.stat().st_mode & 0o077, 0)
            captures.append((name, run_dir))
        self.assertNotEqual(captures[0][1], captures[1][1])
        for name, run_dir in captures:
            self.env["UPDATE_RUN"] = str(run_dir)
            self.run_cmd(["bash", "-c", candidates])
            self.assertEqual((run_dir / "candidates.txt").read_text(), name + "\n")


if __name__ == "__main__":
    unittest.main(verbosity=2)
