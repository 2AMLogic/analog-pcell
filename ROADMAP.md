# Roadmap

A from-scratch, MIT-licensed Rust library and CLI that turns an analog netlist and its matching constraints into a placement and routing plan: symmetry, common-centroid and proximity groups solved against a PDK's spacing rules.

This file orders the work. The plan is [`README.md`](README.md) §The plan, the
rules are [`CLAUDE.md`](CLAUDE.md) and [`CONTRIBUTING.md`](CONTRIBUTING.md), and
the live queue is the issue tracker.

## Where it stands

The constraint model and checker exist ([`docs/formats.md`](docs/formats.md)),
with a first symmetry-aware placer and a first matched-net router. The
licence gate, format, clippy and test jobs run in CI. There is no pattern
generator.

## Now

2. Common-centroid and interdigitated pattern generator.

## Next

3. Symmetry-constrained placer.

## Later

4. Matched-net router.
5. `klayout-tools` plan emission and retargeting.

## Not planned

The work README §What this repo does not do leaves to sibling projects, and
anything [`CONTRIBUTING.md`](CONTRIBUTING.md) rules out.
