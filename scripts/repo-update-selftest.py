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
        self.env.update(APPLY=str(self.repo), UPDATE_RUN=str(self.tmp), LAND=str(ROOT))
        root = ".claude" if operation == "stage-direct" else ".loom"
        code = block("landing", "stage-loom").replace("<tool-root>", root)
        return self.run_cmd(["bash", "-c", code], check=check)

    def commit(self, message):
        self.git("add", "-A")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@localhost",
                 "commit", "-qm", message)

    def bind(self, run, operation="bind", check=True):
        return self.run_cmd([sys.executable, HELPER, operation, self.repo, run], check=check)

    def install_helper(self):
        (self.repo / "scripts").mkdir(exist_ok=True)
        shutil.copy2(HELPER, self.repo / "scripts")

    def staged_update(self, resync='sh -c "echo new > managed"'):
        """Apply a direct update from a foreign cwd, in a shell of its own."""
        self.install_helper()
        (self.repo / "managed").write_text("old\n")
        self.commit("installed")
        run = self.tmp / "run"
        run.mkdir()
        elsewhere = self.tmp / "elsewhere"
        elsewhere.mkdir()
        branch = self.git("symbolic-ref", "--short", "HEAD").strip()
        self.env.update(APPLY=str(run / "worktree"), UPDATE_RUN=str(run), CUR=branch,
                        LAND_SHAPE="feature", GIT_AUTHOR_NAME="Fixture",
                        GIT_AUTHOR_EMAIL="fixture@localhost", GIT_COMMITTER_NAME="Fixture",
                        GIT_COMMITTER_EMAIL="fixture@localhost")
        self.bind(run)
        apply_block = block("update", "check-guards-installed.sh").replace("<tool-root>", ".claude")
        code = f'cd "{elsewhere}"\nRESYNC=({resync})\n' + apply_block
        self.run_cmd(["bash", "-c", code])
        self.assertEqual(list(elsewhere.iterdir()), [])
        return Path(self.env["APPLY"])

    def stage_update(self):
        code = block("landing", "stage-loom").replace("<tool-root>", ".claude")
        self.run_cmd(["bash", "-c", code])

    def land(self):
        code = 'MSG="update"\n' + block("landing", "merge-base")
        return self.run_cmd(["bash", "-c", code], check=False)

    def test_direct_update_excludes_concurrent_writes(self):
        apply = self.staged_update()
        self.assertEqual((self.repo / "managed").read_text(), "old\n")
        (self.repo / "draft").write_text("unrelated")
        self.stage_update()
        self.assertEqual(self.git("-C", str(apply), "diff", "--cached", "--name-only"), "managed\n")
        result = self.land()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.repo / "managed").read_text(), "new\n")
        self.assertEqual(self.git("status", "--porcelain"), "?? draft\n")
        self.assertFalse(apply.exists())

    def test_landing_resumes_after_commit(self):
        apply = self.staged_update()
        self.stage_update()
        self.git("-C", str(apply), "commit", "-qm", "update")
        update = self.git("-C", str(apply), "rev-parse", "HEAD")
        result = self.land()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.git("rev-parse", "HEAD"), update)
        self.assertFalse(apply.exists())

    def test_refused_landing_keeps_the_update(self):
        apply = self.staged_update()
        self.stage_update()
        (self.repo / "managed").write_text("local edit\n")
        for _ in range(2):
            result = self.land()
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue(apply.exists())
        self.assertEqual((self.repo / "managed").read_text(), "local edit\n")

    def test_apply_refuses_inputs_that_changed_after_preview(self):
        self.install_helper()
        (self.repo / "managed").write_text("old\n")
        self.commit("installed")
        run = self.tmp / "run"
        run.mkdir()
        apply = run / "worktree"
        self.env.update(APPLY=str(apply), UPDATE_RUN=str(run))
        code = ('RESYNC=(sh -c "echo new > managed")\n' + block("update", "check-guards-installed.sh")
                .replace("<tool-root>", ".claude"))

        def refused(in_place=False):
            self.env["APPLY"] = str(self.repo if in_place else apply)
            result = self.run_cmd(["bash", "-c", code], check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("fresh preview", result.stderr)
            self.assertFalse(apply.exists())
            self.assertEqual((self.repo / "managed").read_text(), "old\n")

        refused()  # no preview at all
        pins = self.repo / ".repo/resync-ignore"
        pins.parent.mkdir()
        # An uncommitted pin would be missing from a private checkout of HEAD.
        pins.write_text("managed\n")
        result = self.bind(run, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Commit or remove", result.stderr)
        self.bind(run, "bind-in-place")
        pins.write_text("other\n")
        refused(in_place=True)
        pins.unlink()
        self.bind(run)
        pins.write_text("managed\n")
        refused()  # pin added after the preview
        pins.unlink()
        self.bind(run)
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@localhost",
                 "commit", "--allow-empty", "-qm", "local commit after preview")
        refused()  # HEAD moved after the preview

    def test_squash_merge_option_still_lands(self):
        apply = self.staged_update()
        self.stage_update()
        self.git("config", f"branch.{self.env['CUR']}.mergeOptions", "--squash")
        result = self.land()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.repo / "managed").read_text(), "new\n")
        self.assertEqual(self.git("status", "--porcelain"), "")
        self.assertEqual(self.git("log", "-1", "--format=%s"), "update\n")
        self.assertFalse(apply.exists())

    def test_installer_receipt_survives_landing(self):
        receipt = ".claude/skills/repo/.install-local.json"
        (self.repo / ".gitignore").write_text(receipt + "\n")
        resync = (f'sh -c "echo new > managed; mkdir -p .claude/skills/repo; '
                  f'echo source > {receipt}"')
        apply = self.staged_update(resync)
        self.stage_update()
        result = self.land()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(apply.exists())
        self.assertEqual((self.repo / receipt).read_text(), "source\n")
        self.assertEqual(self.git("status", "--porcelain"), "")

    def test_local_modification_candidates_match_each_producer(self):
        # Repo Skills: run the installed resync against a minimal source clone.
        source = self.tmp / "source"
        files = {
            "install.sh": "",
            "VERSION": "9.9.9\n",
            "skills/repo/SKILL.md": "new\n",
            "commands/repo/help.md": "upstream\n",
            "lib/render.sh": "render() { cat; }\nrender_repo_identity() { :; }\n"
                             "render_assert_no_placeholders() { :; }\n",
            "lib/metadata.sh": "REPO_SKILLS_LAYOUT_VERSION=1\n",
        }
        for rel, body in files.items():
            (source / rel).parent.mkdir(parents=True, exist_ok=True)
            (source / rel).write_text(body)
        for rel, body in {".claude/skills/repo/install-metadata.json": '{"layout_version": 1}',
                          ".claude/commands/repo/help.md": "local\n"}.items():
            (self.repo / rel).parent.mkdir(parents=True, exist_ok=True)
            (self.repo / rel).write_text(body)
        resync = ROOT / ".claude/skills/repo/scripts/resync-installed.sh"
        preview = self.run_cmd(["bash", str(resync), "--dry-run", "--source", str(source)],
                               check=False)
        self.assertEqual(preview.returncode, 2, preview.stderr)
        # Loom: execute the installed script's own preview line.
        script = (ROOT / ".loom/scripts/resync-installed.sh").read_text()
        line = re.search(r"^ *printf .*would \$\{verb_pres\}.*$", script, re.M)
        self.assertIsNotNone(line, "Loom's resync preview format changed upstream")
        loom = self.run_cmd(["bash", "-c", "BOLD= NC= verb_pres=update rel=roles/guide.md\n"
                             + line.group()]).stdout
        (self.tmp / "dryrun.log").write_text(preview.stdout + loom)
        self.env["UPDATE_RUN"] = str(self.tmp)
        self.run_cmd(["bash", "-c", block("update", "> candidates.txt")])
        self.assertEqual((self.tmp / "candidates.txt").read_text().splitlines(),
                         [".claude/commands/repo/help.md", "roles/guide.md"])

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
        self.install_helper()
        self.git("worktree", "add", "-q", "--detach", self.env["APPLY"], "HEAD")
        self.bind(self.tmp)
        apply_block = block("update", "check-guards-installed.sh").replace("<tool-root>", ".loom")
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
        funcs = []
        for name in ["_resync_stage_command", "print_output_mode_next_steps"]:
            match = re.search(rf"^{name}\(\) \{{.*?^\}}$", script, re.M | re.S)
            self.assertIsNotNone(match, f"Loom's resync reshaped {name} upstream")
            funcs.append(match.group())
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
        self.install_helper()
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
