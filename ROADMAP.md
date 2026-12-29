# Roadmap

A from-scratch, MIT-licensed Rust library and CLI that turns an analog netlist and its matching constraints into a placement and routing plan: symmetry, common-centroid and proximity groups solved against a PDK's spacing rules.

This file orders the work. The plan is [`README.md`](README.md) §The plan, the
rules are [`CLAUDE.md`](CLAUDE.md) and [`CONTRIBUTING.md`](CONTRIBUTING.md), and
the live queue is the issue tracker.

## Where it stands

The constraint model and checker exist ([`docs/formats.md`](docs/formats.md)),
with a first pattern generator, a first symmetry-aware placer, a first
matched-net router, and a first emitter of `klt gen-compose` requests from a
checked placement ([`docs/klt-contract.md`](docs/klt-contract.md)). The
licence gate, format, clippy and test jobs run in CI.

## Now

2. Common-centroid and interdigitated pattern generator.

## Next

3. Symmetry-constrained placer.

## Later

4. Matched-net router.
5. `klayout-tools` plan emission and retargeting. A first `emit` writes the
   request from a placement the checker accepts, and with `--routes` hands
   the router's own routes to `klt` as the paths it draws;
   [`scripts/klt-emit.py`](scripts/klt-emit.py) runs `klt gen-compose`,
   `klt drc` and pin-anchored `klt lvs` on it for the `sky130`,
   `gf180mcu` and `sg13g2` cases, which take their axes and nets from one
   constraint document, and for a `sky130` case whose mirrored pair is routed
   by the planner, one whose four-pin net is routed with the landing pads
   `klt` draws, and the `sky130` OTA drawn entirely with the planner's routes.
   Doing the same for the `gf180mcu` and `sg13g2` OTA cases remains open.

## Not planned

The work README §What this repo does not do leaves to sibling projects, and
anything [`CONTRIBUTING.md`](CONTRIBUTING.md) rules out.
