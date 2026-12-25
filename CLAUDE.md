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
