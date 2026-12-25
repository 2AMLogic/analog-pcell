# Roadmap

A from-scratch, MIT-licensed Rust library and CLI that turns an analog netlist and its matching constraints into a placement and routing plan: symmetry, common-centroid and proximity groups solved against a PDK's spacing rules.

This file orders the work. The plan is [`README.md`](README.md) §The plan, the
rules are [`CLAUDE.md`](CLAUDE.md) and [`CONTRIBUTING.md`](CONTRIBUTING.md), and
the live queue is the issue tracker.

## Where it stands

A seed skeleton. The licence gate, format, clippy and test jobs run in CI. There
is no engine code.

## Now

1. Constraint model and checker.

## Next

2. Common-centroid and interdigitated pattern generator.
3. Symmetry-constrained placer.

## Later

4. Matched-net router.
5. `klayout-tools` plan emission and retargeting.

## Not planned

The work README §What this repo does not do leaves to sibling projects, and
anything [`CONTRIBUTING.md`](CONTRIBUTING.md) rules out.
