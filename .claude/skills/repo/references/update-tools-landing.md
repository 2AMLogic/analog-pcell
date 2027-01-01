# `/repo:update-tools` Reference — Landing (step 5)

Companion to `commands/repo/update-tools.md` (steps 4–5). Skip this procedure on the `uncommitted` shape. The default landing behavior and explicit confirmation for pushing the `tooling/…` branch stay inline in the command.

1. **Stage the installer's footprint** in `$APPLY`, the private worktree step 4
   applied the update in. Keep the private `$UPDATE_RUN` from step 4, and carry
   both absolute paths into each shell that runs a later step.

   ```bash
   FOOTPRINT="$LAND/scripts/repo-update-footprint.py"
   if [ "<tool-root>" = .loom ]; then
     python3 "$FOOTPRINT" stage-loom "$APPLY" "$UPDATE_RUN" || exit 1
   else
     python3 "$FOOTPRINT" stage-direct "$APPLY" "$UPDATE_RUN" || exit 1
   fi
   ```

   Both forms stop before touching an existing index with staged changes.
   A direct update stages the paths that became dirty after step 4's snapshot,
   including individual untracked files and deletions. For Loom, only paths in
   the apply log's literal `git add` recipe are eligible. A checkout hook's
   other files stay in the worktree. A withheld or unrecognized recipe requires
   inspection there.

2. **Cross-check the flagged set before committing.** Show the staged
   footprint and its net line delta.

   ```bash
   git -C "$APPLY" diff --cached --stat
   git -C "$APPLY" diff --cached --numstat | awk -F '\t' '{printf "%+d\t%s\n", $1 - $2, $3}' | sort -n
   ```

   **Any file from step 4's `LOCAL MODIFICATIONS` set whose net delta is
   negative must be called out by name in the landing summary** — e.g.
   `roles/guide.md: -81 lines — flagged local modification was overwritten;
   re-apply before committing`. Never let it land silently. If the operator
   chose *apply and re-patch*, re-apply the patch **now**, before the commit,
   and re-run the two commands above until that file is no longer
   net-negative; if the patch will not re-apply cleanly, stop and report
   rather than committing the loss.

   A net-negative file that was **not** in the flagged set is normally a
   genuine upstream trim — mention it in the summary, but it needs no action.
   If step 4 flagged nothing, say so explicitly ("no repo-local modifications
   flagged") so the absence is a reported result rather than an unasked
   question.

   An empty index skips the commit; still run the block below, which lands a
   commit left by an earlier attempt and releases a clean staging worktree.

3. **Commit + land on the checkout step 4 selected — without ever committing
   straight to the default branch.**

   When `<this-repo>`'s default branch carries a PR-required ruleset or legacy
   branch protection, a local merge into `$DEFAULT` is a dead end: the commit
   cannot be pushed, and recovering means a manual cherry-pick and reset
   (repo#530). That is why step 4 selected the landing checkout before the
   update ran. Every shape commits in `$APPLY`, a detached worktree, and
   fast-forwards `$LAND`'s branch to that commit.

   ```bash
   MSG="chore(tooling): update <tool> <old>→<new>"
   # Commit-drift update (version identical on both sides): <old>→<new> would
   # read "0.9.0→0.9.0" and say nothing. Use the installed commits instead:
   #   chore(tooling): update <tool> 0.9.0 (abc1234→def5678)
   #
   # Loom is the exception — use its own recognized subject (see below):
   #   MSG="chore(loom): resync installed Loom to v<new>"
   ```

   **Loom's commit subject is not negotiable.** Loom's
   `resync-installed.sh` local-divergence guard trusts an installed file only
   when its last commit subject matches `RESYNC_COMMIT_SUBJECT_RE`, and the
   generic `chore(tooling): update …` subject does not match. Commit a Loom
   update with a subject that does, and every other tool keeps the generic one:

   | Tool | `$MSG` |
   |------|--------|
   | Loom | `chore(loom): resync installed Loom to v<new>` |
   | Repo Skills, Anvil, kicad-tools | `chore(tooling): update <tool> <old>→<new>` |

   `<new>` must be a plain `X.Y.Z` — the regex is end-anchored, so nothing but
   an optional ` (#N)` may follow it. This also covers the commit-drift case:
   if Loom's version is identical on both sides, still emit the `v<new>` form,
   because the regex has no sha form. (Companion issue proposing a
   content-based guard: rjwalters/loom#12618.)

   This block is safe to re-run: it resumes an attempt that stopped after the
   commit, and keeps the staging worktree until the branch contains it.

   ```bash
   : "${LAND:?}" "${APPLY:?}"
   for var in GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY; do
     [ -z "${!var+set}" ] || { echo "ERROR: unset $var before landing. The update is kept in $APPLY." >&2; exit 1; }
   done
   if [ "$APPLY" != "$LAND" ]; then
     WANT="$CUR"   # equals $DEFAULT on the default shape
     if [ "$LAND_SHAPE" = "tooling" ]; then WANT="$BRANCH"; fi
     rc=0
     git -C "$APPLY" diff --cached --quiet --ignore-submodules=none HEAD -- || rc=$?
     case "$rc" in
       0) ;;   # nothing staged: a no-op, or already committed by an earlier run
       1)
         # A refused commit STOPS the run (repo#1614): the update stays staged.
         git -C "$APPLY" commit -m "$MSG" \
           || { echo "ERROR: the commit was refused. The update is staged, intact, in $APPLY — fix the cause, then re-run this block. Nothing was removed." >&2; exit 1; } ;;
       *) exit 1 ;;   # git diff failed to read the index
     esac
     UPDATE_HEAD="$(git -C "$APPLY" rev-parse HEAD)" || exit 1
     [ "$(git -C "$LAND" symbolic-ref --short HEAD)" = "$WANT" ] \
       || { echo "ERROR: $LAND is no longer on '$WANT'. The update is kept in $APPLY." >&2; exit 1; }
     if git -C "$LAND" merge-base --is-ancestor "$UPDATE_HEAD" HEAD; then
       echo "already current — '$WANT' contains $UPDATE_HEAD; nothing to land."
     else
       # --no-autostash: under merge.autoStash git would stash $LAND's edit,
       # land the commit and exit 0 with the re-application left as an index
       # conflict. --no-overwrite-ignore: by default git silently replaces an
       # ignored local file with the update's (repo#1616).
       # --no-squash --commit: branch.<name>.mergeOptions=--squash would stage
       # the update, leave HEAD where it was and still exit 0.
       git -C "$LAND" merge --ff-only --no-squash --commit --no-autostash \
         --no-overwrite-ignore "$UPDATE_HEAD" \
         || { echo "ERROR: '$WANT' refused the fast-forward. Nothing was lost: $LAND keeps its own uncommitted changes — an ignored file too — and the complete update commit is in $APPLY (git -C $APPLY show --stat HEAD). Resolve $LAND's edits (commit or stash them, or move an ignored file aside), then re-run this block. Do not remove $APPLY until the update has landed." >&2; exit 1; }
       [ "$(git -C "$LAND" symbolic-ref --short HEAD)" = "$WANT" ] \
         && git -C "$LAND" merge-base --is-ancestor "$UPDATE_HEAD" HEAD \
         || { echo "ERROR: '$WANT' does not contain $UPDATE_HEAD after the merge. The update is kept in $APPLY; inspect $LAND (git status)." >&2; exit 1; }
       echo "Landed $UPDATE_HEAD on '$WANT' in $LAND."
     fi
     # Transfer this tool's machine-local receipt and verify it before cleanup.
     # If other ignored outputs exist, the helper retains staging until their
     # transfer or recreation is verified (see below).
     KEEP_ARGS=(--apply "$APPLY")
     if [ "${LOCAL_OUTPUTS_VERIFIED:-0}" = 1 ]; then KEEP_ARGS+=(--local-outputs-verified); fi
     python3 "$LAND/scripts/repo-update-footprint.py" keep-local "$LAND" "$UPDATE_RUN" "${KEEP_ARGS[@]}" || exit 1
     # A PLAIN remove, never --force. -c status.showUntrackedFiles=normal: the
     # remove's clean check must see a hook's untracked leftover that an
     # operator's `no` setting hides.
     git -C "$LAND" -c status.showUntrackedFiles=normal worktree remove "$APPLY" \
       || { echo "ERROR: '$WANT' holds the update, but the staging worktree at $APPLY could not be removed — it holds uncommitted changes. Look at them (git -C $APPLY status --untracked-files=all) before removing it by hand." >&2; exit 1; }
   fi
   ```

   The block transfers the selected tool's ignored receipt (such as
   `.anvil/.install-local.json` or `.claude/skills/repo/.install-local.json`)
   and known private tool files (Anvil's `VALUES.local.md` voice document)
   to `$LAND` and verifies the copies before removal. The helper stops if a
   machine-local destination is tracked, has changed since preview, or cannot
   be verified.
   If it reports additional ignored outputs, staging remains available.
   Transfer or recreate the files the tool needs in `$LAND` and verify the
   result. For example, Anvil's generated virtual environment is path-dependent;
   recreate it with `uv sync --project "$LAND/.anvil"` if the update built one,
   then verify it. Set `LOCAL_OUTPUTS_VERIFIED=1` and re-run the landing block
   only after those outputs have been accounted for; it resumes at the landed
   commit and verifies the receipt again.

   The fast-forward is refused when `$LAND` moved after the update
   was staged, or when it carries an uncommitted edit — or an untracked file, an
   *ignored* one included — on a path the update also changes (repo#1614,
   repo#1616).

   **Pushing the `tooling/…` branch and opening the PR happens only on
   explicit operator confirmation — never automatically:**

   ```bash
   # $BRANCH here is the name re-derived from $WT in step 4 — the actual local
   # branch — so this pushes the right refspec on both worktree paths. Using
   # the requested `tooling/update-…` name on the worktree.sh path would fail
   # with `src refspec … does not match any`, since the branch there is
   # `feature/tooling/update-…`.
   git -C "$WT" push -u origin "$BRANCH"
   gh pr create --head "$BRANCH" --base "$DEFAULT" --title "$MSG" \
     --body "Automated tool bump via /repo:update-tools (Safety Rule 5 carve-out)."
   ```

   This is a **narrow carve-out of Safety Rule 5** ("never push"), scoped to
   the `tooling/…` branch alone, confirmed by the operator each time — not a
   repeal of the rule. Rule 5's prohibition on pushing `$DEFAULT` itself is
   unchanged: nothing in this path ever pushes `$DEFAULT`, protected or not.

4. **Report** the resulting commit (`git -C "$LAND" log --oneline -1`), the
   flagged-set outcome from item 2, which `$LAND_SHAPE` was taken and why
   (`default` / `feature` / `tooling` — on `tooling`, quote
   `$PROTECTION_SOURCE` as the detector set it, e.g. "ruleset rule(s):
   pull_request", and name `$BRANCH`, the branch actually landed on, which
   the `worktree.sh` path `feature/`-prefixes; for Loom, that it was staged
   through `--output` and the primary checkout was not written), and — for
   the two shapes that
   stop at a local commit (`default`, `feature`) — a reminder that it has
   **not** been pushed (run `git push` explicitly to share it). The `tooling`
   shape's PR, once opened, is already shared; report its URL instead of a
   push reminder.

   After a successful landing or a confirmed no-op, remove this invocation's
   scratch files. Keep them with the worktree when inspection or retry is needed.

   ```bash
   ( cd "${UPDATE_RUN:?}" && rm -f dryrun.log candidates.txt inputs before.z apply.log ) && rmdir "$UPDATE_RUN"
   ```
