# Working in analog-pcell

A from-scratch, MIT-licensed Rust library and CLI that turns an analog netlist and its matching constraints into a placement and routing plan: symmetry, common-centroid and proximity groups solved against a PDK's spacing rules. Read [`README.md`](README.md) for the plan and
[`CONTRIBUTING.md`](CONTRIBUTING.md) before writing code.

## Rules for this repo

- **Licence boundary.** Never copy or translate code, comments, grammars, or
  test files from another EDA tool. Copyleft tool sources (KLayout (GPL-3.0) or any GPL/LGPL/AGPL analog layout tool)
  may be opened **only** on a `Spec:` issue by a reading session that writes
  prose/math behavioural notes under `docs/specs/` and zero engine code
  (`CONTRIBUTING.md` §The spec route for copyleft sources).
- **Published specs and external oracles.** Implement from published
  specifications, peer-reviewed literature, and first-principles math, and test
  against exhaustive enumeration on small cases, closed-form centroid and gradient results, and KLayout DRC/LVS through the `klt` command line, run strictly as an external black-box program.
- **Bounded, deterministic agent output.** CLI and library reports emit
  deterministic JSON schemas and put explicit bounds on lists that can grow. The
  same input and seed give the same bytes.
- **No unmeasured performance claims.** Every speed or accuracy claim in docs
  must cite the benchmark, hardware, reference version, and reproducing command.
- **Public repo.** Nothing from any private 2AM Logic repository (unpublished
  designs, internal fleet topology, unreleased plans) enters code, docs, issues,
  or commit messages here.
- **Siblings first.** Coordinate shared interchange formats with `klayout-tools`, `pdks`, `ariadne-pnr` and `pex`
  rather than inventing duplicate ad-hoc schemas. README §What this repo does
  not do is the boundary with them.

## Direction

Where this project is going, and what is next, is in [`ROADMAP.md`](ROADMAP.md).
Read it before proposing or planning work. `WORK_PLAN.md`, once generated, is a
snapshot of the tracker, not direction.

<!-- BEGIN LOOM ORCHESTRATION -->
This repository uses [Loom](https://github.com/2AMLogic/loom) for AI-powered development orchestration — see the Loom repository for the full guide (roles, labels, worktrees, configuration). When installed, Loom also writes a locally-substituted copy of that guide to `.loom/CLAUDE.md`.

Work is coordinated through `loom:` labels on issues and pull requests, and the same roles run either under `loom-daemon` or by hand in an attended session — daemon mode is optional. Create the labels once with `.loom/scripts/sync-labels.sh` (an install ships `.github/labels.yml` but does not create the labels on the forge). A pull request ready for review carries `loom:review-requested`; Judge reviews it and applies `loom:pr` (approved) or `loom:changes-requested`; Doctor fixes a `loom:changes-requested` pull request and returns it to `loom:review-requested`. Only a `loom:pr` pull request gets merged, and always via this repo's merge script (`.loom/scripts/merge-pr.sh`) — never a raw forge merge command such as `gh pr merge`. Full state machine: `.loom/docs/label-state-machine.md`.
<!-- END LOOM ORCHESTRATION -->

<!-- BEGIN REPO-SKILLS -->
This repository has [Repo Skills](https://github.com/2AMLogic/repo) v0.31.11 installed —
general repository hygiene and environment commands invoked as `/repo:<command>`. Run
`/repo:help` for the command list, or see `.claude/skills/repo/SKILL.md` for the full
guide. Hygiene commands apply safe, reversible fixes by default and report each
change; run with `--ask` to review first, and `--prune` to allow irreversible
removals. Managed by `install.sh` — edit outside the markers only.
<!-- END REPO-SKILLS -->
