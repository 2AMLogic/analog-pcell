# `/repo:update-tools` Reference — Landing (step 5)

Companion to `commands/repo/update-tools.md` (steps 4–5). Read item 1 in step 4, before applying the update, then finish the remaining landing procedure in step 5. The default landing behavior and explicit confirmation for pushing the `tooling/…` branch stay inline in the command.

1. **Isolate the installer's footprint.** Keep the private `$UPDATE_RUN` from
   step 4 for this tool. Carry the absolute path to the landing checkout's
   helper into each shell that runs a later step.

   Before applying a direct update in step 4, save its existing dirty paths.
   A staged Loom resync produces its own managed path list at apply time.

   ```bash
   FOOTPRINT="$LAND/scripts/repo-update-footprint.py"
   if [ "$APPLY" = "$LAND" ]; then
     python3 "$FOOTPRINT" snapshot "$LAND" "$UPDATE_RUN" || exit 1
   fi
   ```

   After apply, stage the update in the checkout that received it.

   ```bash
   if [ "$APPLY" = "$LAND" ]; then
     python3 "$FOOTPRINT" stage-direct "$LAND" "$UPDATE_RUN" || exit 1
   else
     python3 "$FOOTPRINT" stage-loom "$APPLY" "$UPDATE_RUN" || exit 1
   fi
   ```

   Both paths stop before touching an existing index with staged changes.
   A direct update stages newly dirty paths, including individual untracked
   files and deletions. For Loom, only paths in the apply log's literal
   `git add` recipe are eligible. A checkout hook's other files stay in the
   worktree. A withheld or unrecognized recipe requires inspection there.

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

   For an empty index, report "already current" and skip the commit.
   On the tooling shape, the block below also releases a clean staging worktree.

3. **Commit + land on the checkout step 4 selected — without ever committing
   straight to the default branch.**

   A confirmed bump is safe to fast-forward-merge into *local* `$DEFAULT` on an
   unprotected repo (the `default` shape, unchanged below). But when
   `<this-repo>`'s default branch carries a PR-required ruleset or legacy
   branch protection, that local merge is a dead end: the resulting commit
   cannot be pushed straight to `$DEFAULT`, and the only way out by hand is to
   cherry-pick it onto a fresh branch off `origin/$DEFAULT`, open a PR, and
   reset local `$DEFAULT` afterwards (repo#530). That is why step 4 selected
   the checkout *before* the update ran: on the `tooling` shape the updater,
   the footprint snapshot and the commit all happen in the worktree — for
   Loom, in the `--output` staging worktree its resync wrote into, whose
   commit the block below fast-forwards onto the tooling branch — so neither
   local `$DEFAULT` nor the feature branch the run started on is ever written
   to, and for Loom nor is the primary checkout. Exactly one of the three
   blocks below fires, keyed on `$LAND_SHAPE`:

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

   **Shape `default` — unprotected, and on the default branch — the original
   flow, unchanged:**

   ```bash
   if [ "$LAND_SHAPE" = "default" ]; then
     # On the default branch, and it takes a plain push: commit on a
     # short-lived branch, then fast-forward merge it in — lands on the
     # default branch without a straight-to-main commit.
     tmp="tooling/update-<tool>-<new>"
     git -C "$LAND" checkout -b "$tmp"
     git -C "$LAND" commit -m "$MSG"
     git -C "$LAND" checkout "$DEFAULT"
     git -C "$LAND" merge --ff-only "$tmp"
     git -C "$LAND" branch -d "$tmp"
   fi
   ```

   **Shape `feature` — on a feature branch, and no `--branch` was passed:**

   ```bash
   if [ "$LAND_SHAPE" = "feature" ]; then
     # Commit here and report where it landed — do NOT switch branches
     # mid-session and disturb the user's working state.
     git -C "$LAND" commit -m "$MSG"
     echo "Landed the update on '$CUR' (not '$DEFAULT') — you are on a feature branch."
   fi
   ```

   An explicit `--branch` never reaches this block: step 4 routed it to the
   `tooling` shape whatever the current branch is (repo#1404).

   **Shape `tooling` — the default branch is protected, or `--branch` forced
   it from either branch:**

   ```bash
   if [ "$LAND_SHAPE" = "tooling" ]; then
     # An empty index = the updater was a no-op (repo#1614): land nothing,
     # and on Loom's staged path drop the idle staging worktree — a PLAIN remove,
     # which refuses one that still holds changes instead of discarding them.
     # `-c status.showUntrackedFiles=normal` keeps that refusal honest: the
     # remove's own clean check honours the operator's `no` setting, and would
     # delete an untracked file it no longer lists (repo#1616).
     if git -C "$APPLY" diff --cached --quiet --ignore-submodules=none HEAD --; then
       if [ "$APPLY" != "$LAND" ]; then
         git -C "$LAND" -c status.showUntrackedFiles=normal worktree remove "$APPLY" \
           || { echo "ERROR: nothing to commit, but the staging worktree at $APPLY is not clean and was kept — inspect it (git -C $APPLY status --untracked-files=all) before removing it." >&2; exit 1; }
       fi
       echo "already current — the updater changed nothing in $APPLY; nothing to commit."
     else
       [ "$?" -eq 1 ] || exit 1   # git diff failed to read the index
       # $APPLY, not $LAND: Loom's update was written into its --output staging
       # worktree; every other tool's into $LAND itself ($APPLY = $LAND there).
       # A refused commit STOPS the run (repo#1614): the update is intact in
       # $APPLY's index, and nothing below may remove that checkout.
       git -C "$APPLY" commit -m "$MSG" \
         || { echo "ERROR: the commit was refused. The update is staged, intact, in $APPLY — fix the cause, then re-run this block; the paths are still staged there. Nothing was removed." >&2; exit 1; }
       # A staged Loom run committed in $APPLY — a detached worktree based on
       # $LAND's HEAD — so bring that commit onto the tooling branch by a
       # fast-forward, then drop the staging worktree.
       # --no-autostash: under merge.autoStash git would stash $LAND's edit,
       # land the commit and exit 0 with the re-application left as an index
       # conflict. --no-overwrite-ignore: by default git silently replaces an
       # ignored local file with the update's (repo#1616).
       if [ "$APPLY" != "$LAND" ]; then
         git -C "$LAND" merge --ff-only --no-autostash --no-overwrite-ignore "$(git -C "$APPLY" rev-parse HEAD)" \
           || { echo "ERROR: '$BRANCH' refused the fast-forward. Nothing was lost: $LAND keeps its own uncommitted changes — an ignored file too — and the complete update commit is in $APPLY (git -C $APPLY show --stat HEAD). Inspect it (git -C $APPLY status --untracked-files=all), resolve $LAND's edits (commit or stash them, or move an ignored file aside), then retry the merge (keep --no-autostash --no-overwrite-ignore) or cherry-pick that commit by sha. Do not remove $APPLY until the update has landed." >&2; exit 1; }
         # A PLAIN remove: the worktree is clean once its commit is on the branch.
         # Never --force here — that is what discarded a refused commit.
         # -c status.showUntrackedFiles=normal: the remove's clean check must
         # see a hook's untracked leftover that an operator's `no` setting hides.
         git -C "$LAND" -c status.showUntrackedFiles=normal worktree remove "$APPLY" \
           || { echo "ERROR: the update landed on '$BRANCH', but the staging worktree at $APPLY could not be removed — it holds uncommitted changes. Look at what it holds (git -C $APPLY status --untracked-files=all) before removing it by hand: a plain worktree remove succeeds once it is clean, and --force would discard whatever is there." >&2; exit 1; }
       fi
       echo "Landed on '$BRANCH' in $LAND instead of '$CUR' ($PROTECTION_SOURCE)."
     fi
   fi
   ```

   The fast-forward is refused when `$LAND` moved after the resync was staged
   against its HEAD, or when `$LAND` carries an uncommitted edit — or an
   untracked file, an *ignored* one included — on a path the update also
   changes (repo#1614, repo#1616). The two flags are what make that hold
   under an operator's git config: under `merge.autoStash` git would stash the
   edit, land the commit and exit 0 with the re-application left as an index
   conflict, and by default it silently replaces an ignored file. Nothing is
   lost either way: `$LAND` keeps its own changes, and the complete update
   commit exists in the staging worktree, which is kept. Inspect it first
   (`git -C "$APPLY" status --untracked-files=all` to see what it holds,
   `git -C "$APPLY" show --stat HEAD` for the update), then commit or stash
   `$LAND`'s edits — or move the ignored file aside — and retry the
   `merge --ff-only --no-autostash --no-overwrite-ignore`, or cherry-pick that
   commit onto `$BRANCH` by sha; remove `$APPLY` — with a plain
   `worktree remove`, never `--force` — only after the update has landed.

   Fast-forward-merging into local `$DEFAULT` here would be worse than useless
   — the commit would exist only where the operator cannot push it, and
   recovering means exactly the manual cherry-pick-and-reset repo#530
   describes. Skipping straight to a branch avoids ever creating that
   unpushable commit.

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
   ( cd "${UPDATE_RUN:?}" && rm -f dryrun.log candidates.txt before.z apply.log ) && rmdir "$UPDATE_RUN"
   ```
