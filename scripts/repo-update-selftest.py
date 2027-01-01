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
                    "LAND": str(self.repo), "LC_ALL": "C", "GIT_AUTHOR_NAME": "Fixture",
                    "GIT_AUTHOR_EMAIL": "fixture@localhost", "GIT_COMMITTER_NAME": "Fixture",
                    "GIT_COMMITTER_EMAIL": "fixture@localhost"}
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
        root = ".claude/skills/repo" if operation == "stage-direct" else ".loom"
        code = block("landing", "stage-loom").replace("<tool-root>", root)
        return self.run_cmd(["bash", "-c", code], check=check)

    def commit(self, message):
        self.git("add", "-A")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@localhost",
                 "commit", "-qm", message)

    def write_files(self, root, files):
        for name, contents in files.items():
            target = root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(contents)

    def install_helper(self):
        (self.repo / "scripts").mkdir(exist_ok=True)
        shutil.copy2(HELPER, self.repo / "scripts")

    def source_clone(self, files=None):
        self.upstream = self.tmp / "upstream"
        self.source = self.tmp / "source clone"
        self.upstream.mkdir()
        self.git("-C", str(self.upstream), "init", "-q")
        self.write_files(self.upstream, files or {})
        self.git("-C", str(self.upstream), "add", "-A")
        self.git("-C", str(self.upstream), "commit", "--allow-empty", "-qm", "source")
        self.git("clone", "-q", str(self.upstream), str(self.source))
        self.env.update(SOURCE=str(self.source), SOURCE_MODE="git")

    def recipe(self, marker):
        return block("update", marker).replace("<tool-root>", self.tool_root)

    def preview(self, shape="feature", tool_root=".claude/skills/repo", installer=None, check=True):
        self.tool_root = tool_root
        self.env.update(LAND_SHAPE=shape, CUR=self.git("symbolic-ref", "--short", "HEAD").strip(),
                        UPDATE_KIND="installer" if installer else "resync")
        setup = self.recipe("mktemp -d")
        if installer:
            setup = f'INSTALLER=({installer})\n' + setup
        # Save the exact Bash array for the apply shell (the published recipe
        # explicitly rebinds it there). The preview block creates the inputs.
        code = (setup + '\ndeclare -p RESYNC > "$UPDATE_RUN/test-command.sh"\n'
                + self.recipe(' > "$UPDATE_RUN/dryrun.log"'))
        result = self.run_cmd(["bash", "-c", code], check=False)
        run = next(line.removeprefix("Update files: ") for line in result.stdout.splitlines()
                   if line.startswith("Update files: "))
        self.env.update(UPDATE_RUN=run, APPLY=str(self.repo if shape == "uncommitted" else Path(run) / "worktree"))
        if check:
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result

    def apply(self, check=True, extra=""):
        elsewhere = self.tmp / "elsewhere"
        elsewhere.mkdir(exist_ok=True)
        code = f'cd "{elsewhere}"\nsource "$UPDATE_RUN/test-command.sh"\n' + extra + "\n"
        result = self.run_cmd(["bash", "-c", code + self.recipe("check-guards-installed.sh")], check=False)
        self.assertEqual(list(elsewhere.iterdir()), [])
        if check:
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result

    def fixture_resync(self, body="echo new > managed\n"):
        script = self.repo / ".claude/skills/repo/scripts/resync-installed.sh"
        script.parent.mkdir(parents=True, exist_ok=True)
        script.write_text('#!/bin/bash\nset -eu\n[ "$1" = --source ] && [[ $2 == */source && $2 != "$SOURCE" ]]\n'
                          'if [ "${3:-}" = --dry-run ]; then echo "  would sync managed"; exit 2; fi\n' + body)
        script.chmod(0o755)

    def staged_update(self, body="echo new > managed\n"):
        """Preview then apply a direct update in fresh shells."""
        self.install_helper()
        self.source_clone()
        self.fixture_resync(body)
        (self.repo / "managed").write_text("old\n")
        self.commit("installed")
        self.preview()
        self.apply()
        return Path(self.env["APPLY"])

    def stage_update(self):
        code = block("landing", "stage-loom").replace("<tool-root>", self.tool_root)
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
        self.source_clone()
        self.fixture_resync()
        (self.repo / "managed").write_text("old\n")
        self.commit("installed")
        pins = self.repo / ".repo/resync-ignore"
        pins.parent.mkdir()
        # An uncommitted pin would be missing from a private checkout of HEAD.
        pins.write_text("managed\n")
        result = self.preview(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Commit or remove", result.stderr)
        self.assertFalse(Path(self.env["APPLY"]).exists())
        pins.unlink()
        self.preview()
        apply = Path(self.env["APPLY"])

        def refused():
            result = self.apply(check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("fresh preview", result.stderr)
            self.assertEqual((apply / "managed").read_text(), "old\n")
            self.assertEqual((self.repo / "managed").read_text(), "old\n")

        pins.write_text("managed\n")
        refused()
        pins.unlink()
        self.git("commit", "--allow-empty", "-qm", "local commit after preview")
        refused()
        self.preview("uncommitted")
        apply = self.repo
        pins.write_text("other\n")
        refused()

    def actual_repo_resync(self):
        self.install_helper()
        self.source_clone({
            "install.sh": "",
            "VERSION": "9.9.9\n",
            "skills/repo/SKILL.md": "new\n",
            "commands/repo/help.md": "upstream\n",
            "commands/repo/audit.md": "unchanged\n",
            "lib/render.sh": "render() { cat; }\nrender_repo_identity() { :; }\n"
                             "render_assert_no_placeholders() { :; }\n",
            "lib/metadata.sh": "REPO_SKILLS_LAYOUT_VERSION=1\n"
                               "metadata_sidecar_json() { printf '{\"source\": \"%s\"}\\n' \"$1\"; }\n",
        })
        self.write_files(self.repo, {
            ".claude/skills/repo/install-metadata.json": '{"layout_version": 1}',
            ".claude/commands/repo/help.md": "local\n",
            ".claude/commands/repo/audit.md": "unchanged\n",
            ".gitignore": ".claude/skills/repo/.install-local.json\n",
        })
        resync = self.repo / ".claude/skills/repo/scripts/resync-installed.sh"
        resync.parent.mkdir(parents=True)
        shutil.copy2(ROOT / resync.relative_to(self.repo), resync)
        self.commit("installed")

    def test_in_place_preview_refuses_later_edits(self):
        self.actual_repo_resync()
        help_file = self.repo / ".claude/commands/repo/help.md"
        # The file is already dirty when preview runs; status-only binding
        # would miss another edit to it with the same porcelain status.
        help_file.write_text("local before preview\n")
        self.preview("uncommitted")
        self.assertIn("would sync .claude/commands/repo/help.md",
                      (Path(self.env["UPDATE_RUN"]) / "dryrun.log").read_text())
        help_file.write_text("local after preview!\n")
        result = self.apply(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fresh preview", result.stderr)
        self.assertEqual(help_file.read_text(), "local after preview!\n")

    def test_preview_refuses_source_fast_forward(self):
        self.actual_repo_resync()
        self.preview()
        apply = Path(self.env["APPLY"])
        report = (Path(self.env["UPDATE_RUN"]) / "dryrun.log").read_text()
        self.assertNotIn("would sync .claude/commands/repo/audit.md", report)
        (self.upstream / "commands/repo/audit.md").write_text("unexpected upstream change\n")
        self.git("-C", str(self.upstream), "commit", "-qam", "change after preview")
        self.git("-C", str(self.source), "pull", "--ff-only")
        result = self.apply(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fresh preview", result.stderr)
        self.assertEqual((apply / ".claude/commands/repo/audit.md").read_text(), "unchanged\n")
        self.assertEqual((apply / ".claude/commands/repo/help.md").read_text(), "local\n")
        # A fresh preview sees the newly selected revision.
        self.preview()
        self.assertIn("would sync .claude/commands/repo/audit.md",
                      (Path(self.env["UPDATE_RUN"]) / "dryrun.log").read_text())

    def test_preview_preserves_an_alternate_index(self):
        self.install_helper()
        self.source_clone()
        self.fixture_resync()
        managed = self.repo / "managed"
        managed.write_text("head\n")
        self.commit("installed")
        index = self.tmp / "alternate index"
        shutil.copy2(self.repo / ".git/index", index)
        self.env["GIT_INDEX_FILE"] = str(index)
        managed.write_text("staged\n")
        self.git("add", "managed")
        managed.write_text("working\n")
        self.tool_root = ".claude/skills/repo"
        self.env.update(LAND_SHAPE="feature", UPDATE_KIND="resync")
        result = self.run_cmd(["bash", "-c", self.recipe("mktemp -d")], check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unset GIT_INDEX_FILE", result.stderr)
        # The helper refuses on its own too, before it creates a worktree.
        staging = self.tmp / "staging"
        result = self.run_cmd([sys.executable, HELPER, "bind", self.repo, self.tmp,
                               "--apply", staging, "--source", self.source, "--kind", "resync",
                               "--tool-root", self.tool_root, "--command", self.tmp / "source"],
                              check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Unset GIT_INDEX_FILE", result.stderr)
        self.assertFalse(staging.exists())
        self.assertEqual(self.git("show", ":managed"), "staged\n")

    def test_apply_reads_the_previewed_source_copy(self):
        self.actual_repo_resync()
        self.preview()
        self.assertNotIn("would sync .claude/commands/repo/audit.md",
                         (Path(self.env["UPDATE_RUN"]) / "dryrun.log").read_text())
        (self.upstream / "commands/repo/audit.md").write_text("later upstream change\n")
        self.git("-C", str(self.upstream), "commit", "-qam", "change after preview")
        # Advance the shared clone after verification, just before the updater.
        moved = 'git -C "$SOURCE" pull -q --ff-only || exit 1\n  ( cd "$APPLY" && "${RESYNC[@]}" )'
        recipe = self.recipe("check-guards-installed.sh")
        self.assertIn('( cd "$APPLY" && "${RESYNC[@]}" )', recipe)
        recipe = recipe.replace('( cd "$APPLY" && "${RESYNC[@]}" )', moved)
        result = self.run_cmd(["bash", "-c", 'source "$UPDATE_RUN/test-command.sh"\n' + recipe], check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        apply = Path(self.env["APPLY"])
        self.assertEqual((self.source / "commands/repo/audit.md").read_text(), "later upstream change\n")
        self.assertEqual((apply / ".claude/commands/repo/audit.md").read_text(), "unchanged\n")
        self.assertEqual((apply / ".claude/commands/repo/help.md").read_text(), "upstream\n")
        receipt = (apply / ".claude/skills/repo/.install-local.json").read_text()
        self.assertEqual(json.loads(receipt)["source"], str(self.source))

    def test_checkout_hook_write_stops_the_preview(self):
        self.install_helper()
        self.source_clone()
        self.fixture_resync()
        (self.repo / "managed").write_text("old\n")
        self.commit("installed")
        hook = self.repo / ".git/hooks/post-checkout"
        hook.write_text("#!/bin/sh\necho hook > managed\n")
        hook.chmod(0o755)
        before = self.git("rev-parse", "HEAD")
        result = self.preview(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("checkout hook", result.stderr)
        self.assertEqual((Path(self.env["APPLY"]) / "managed").read_text(), "hook\n")
        self.assertEqual(self.git("rev-parse", "HEAD"), before)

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

    def test_repo_skills_receipt_survives_landing(self):
        receipt = ".claude/skills/repo/.install-local.json"
        (self.repo / ".gitignore").write_text(receipt + "\n")
        self.write_files(self.repo, {receipt: "prior\n"})
        body = (f'test "$(cat {receipt})" = prior\necho new > managed\n'
                f'echo source > {receipt}\n')
        apply = self.staged_update(body)
        self.stage_update()
        result = self.land()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(apply.exists())
        self.assertEqual((self.repo / receipt).read_text(), "source\n")
        self.assertEqual(self.git("status", "--porcelain"), "")

    def installer_preview(self, extra_output=False, shape="feature", voice=None):
        # The installer has no C7 resync. Require the selected options and an
        # existing target in both invocations, and update its own local receipt.
        body = '''#!/bin/bash
set -eu
[ "$1" = --no-sync ] && [ "$2" = --skills=memo ]
target=$3
[ -d "$target" ] && [ "$PWD" = "$target" ]
if [ "${4:-}" = --dry-run ]; then
  printf 'would install in %s\\n' "$target"
  exit 0
fi
[ "$(cat .anvil/.install-local.json)" = old ]
echo new > managed
echo refreshed > .anvil/.install-local.json
mkdir -p .anvil/voice
if [ ! -e .anvil/voice/VALUES.local.md ] && [ ! -e VALUES.local.md ]; then
  echo template > .anvil/voice/VALUES.local.md
fi
'''
        if extra_output:
            body += "echo local-data > .anvil/required-local\n"
        self.install_helper()
        self.source_clone({"scripts/install-anvil.sh": body})
        self.write_files(self.repo, {"managed": "old\n", ".anvil/.install-local.json": "old\n",
                                     ".gitignore": ".anvil/.install-local.json\n.anvil/required-local\n*.local.md\n"})
        if voice is not None:
            self.write_files(self.repo, {".anvil/voice/VALUES.local.md": voice})
        self.commit("installed")
        self.preview(shape, ".anvil", installer='bash "$SOURCE/scripts/install-anvil.sh" --no-sync --skills=memo')
        return Path(self.env["APPLY"])

    def test_installer_only_preview_apply_and_receipt(self):
        apply = self.installer_preview()
        log = (Path(self.env["UPDATE_RUN"]) / "dryrun.log").read_text()
        self.assertIn(f"would install in {apply}", log)
        self.assertEqual((apply / "managed").read_text(), "old\n")
        # Changing the installer arguments or target after confirmation fails.
        result = self.apply(check=False, extra='RESYNC[3]=--skills=other')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fresh preview", result.stderr)
        result = self.apply(check=False, extra='RESYNC[4]="$LAND"')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fresh preview", result.stderr)
        self.apply()
        self.stage_update()
        result = self.land()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(apply.exists())
        self.assertEqual((self.repo / "managed").read_text(), "new\n")
        self.assertEqual((self.repo / ".anvil/.install-local.json").read_text(), "refreshed\n")
        self.assertEqual((self.repo / ".anvil/voice/VALUES.local.md").read_text(), "template\n")
        self.assertEqual(self.git("status", "--porcelain"), "")

    def test_existing_private_voice_document_is_preserved(self):
        apply = self.installer_preview(voice="consumer values\n")
        self.assertEqual((apply / ".anvil/voice/VALUES.local.md").read_text(), "consumer values\n")
        self.apply()
        self.stage_update()
        result = self.land()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(apply.exists())
        self.assertEqual((self.repo / ".anvil/voice/VALUES.local.md").read_text(), "consumer values\n")

    def test_in_place_installer_preview_apply(self):
        self.assertEqual(self.installer_preview(shape="uncommitted"), self.repo)
        self.apply()
        self.assertEqual((self.repo / "managed").read_text(), "new\n")
        self.assertEqual((self.repo / ".anvil/.install-local.json").read_text(), "refreshed\n")
        self.assertEqual(self.git("status", "--porcelain"), " M managed\n")

    def test_in_place_ignored_managed_file_edit_invalidates_preview(self):
        self.installer_preview(shape="uncommitted", extra_output=True)
        local_file = self.repo / ".anvil/required-local"
        local_file.write_text("keep this private edit\n")
        result = self.apply(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fresh preview", result.stderr)
        self.assertEqual(local_file.read_text(), "keep this private edit\n")
        self.assertEqual((self.repo / "managed").read_text(), "old\n")

    def test_release_source_switch_invalidates_preview(self):
        self.install_helper()
        release = self.tmp / "release"
        self.write_files(release, {"install.sh": '#!/bin/bash\n[ "${2:-}" = --dry-run ] && exit 0\n'
                                                'cat "$(dirname "$0")/payload" > "$1/managed"\n',
                                   "payload": "old release\n"})
        current = self.tmp / "current"
        current.symlink_to(release, target_is_directory=True)
        new_release = self.tmp / "new release"
        shutil.copytree(release, new_release)
        (new_release / "payload").write_text("new release\n")
        self.commit("installed")
        self.env.update(SOURCE=str(current), SOURCE_MODE="release")
        self.preview("uncommitted", ".claude/skills/squad", installer='bash "$SOURCE/install.sh"')
        current.unlink()
        current.symlink_to(new_release, target_is_directory=True)
        result = self.apply(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fresh preview", result.stderr)
        self.assertFalse((self.repo / "managed").exists())
        self.preview("uncommitted", ".claude/skills/squad", installer='bash "$SOURCE/install.sh"')
        self.apply()
        self.assertEqual((self.repo / "managed").read_text(), "new release\n")

    def test_other_ignored_outputs_keep_staging_until_verified(self):
        apply = self.installer_preview(extra_output=True)
        self.apply()
        self.stage_update()
        result = self.land()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(".anvil/required-local", result.stderr)
        self.assertEqual((self.repo / ".anvil/.install-local.json").read_text(), "refreshed\n")
        self.assertEqual((apply / ".anvil/required-local").read_text(), "local-data\n")
        shutil.copy2(apply / ".anvil/required-local", self.repo / ".anvil/required-local")
        self.env["LOCAL_OUTPUTS_VERIFIED"] = "1"
        result = self.land()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(apply.exists())

    def test_changed_local_receipt_keeps_staging(self):
        apply = self.installer_preview()
        self.apply()
        self.stage_update()
        receipt = self.repo / ".anvil/.install-local.json"
        receipt.write_text("local edit after preview\n")
        result = self.land()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(receipt.read_text(), "local edit after preview\n")
        self.assertEqual((apply / ".anvil/.install-local.json").read_text(), "refreshed\n")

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
        self.install_helper()
        self.source_clone()
        resync = self.repo / ".loom/scripts/resync-installed.sh"
        resync.parent.mkdir(parents=True)
        resync.write_text('''#!/bin/bash
set -eu
[ "$1" = --source ] && [[ $2 == */source && $2 != "$SOURCE" ]] && [ "$3" = --output ]
if [ "${5:-}" = --dry-run ]; then exit 2; fi
[ "$4" = "$APPLY" ]
git worktree add -q --detach "$APPLY" HEAD
checker="$APPLY/.loom/scripts/check-guards-installed.sh"
cat > "$checker" <<'EOF'
#!/bin/sh
[ "$1" = --root ] && [ "$2" = "$APPLY" ] && [ "$3" = --quiet ] && exit "$GUARD_RC"
exit 9
EOF
chmod +x "$checker"
exit "$APPLY_RC"
''')
        resync.chmod(0o755)
        self.commit("installed")
        for apply_rc, guard_rc, lands in [(75, 2, False), (75, 0, True), (0, 2, True), (3, 0, False)]:
            with self.subTest(apply_rc=apply_rc, guard_rc=guard_rc):
                self.env.update(GUARD_RC=str(guard_rc), APPLY_RC=str(apply_rc))
                self.preview(tool_root=".loom")
                result = self.apply(check=False)
                self.assertEqual(result.returncode == 0, lands, result.stderr)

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
        self.source_clone()
        self.install_helper()
        resync = self.repo / ".loom/scripts/resync-installed.sh"
        resync.parent.mkdir(parents=True)
        resync.write_text('#!/bin/sh\nprintf "  would update %s\\n" "$CANDIDATE"\nexit 2\n')
        resync.chmod(0o755)
        self.commit("installed")
        captures = []
        for name in ["run A", "run B"]:
            self.env["CANDIDATE"] = name
            self.preview("tooling", ".loom")
            run_dir = Path(self.env["UPDATE_RUN"])
            self.assertEqual(run_dir.stat().st_mode & 0o077, 0)
            captures.append((name, run_dir))
        self.assertNotEqual(captures[0][1], captures[1][1])
        for name, run_dir in captures:
            self.env["UPDATE_RUN"] = str(run_dir)
            self.run_cmd(["bash", "-c", block("update", "> candidates.txt")])
            self.assertEqual((run_dir / "candidates.txt").read_text(), name + "\n")


if __name__ == "__main__":
    unittest.main(verbosity=2)
