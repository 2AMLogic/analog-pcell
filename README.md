# analog-pcell

A from-scratch, MIT-licensed Rust library and CLI that turns an analog netlist and its matching constraints into a placement and routing plan: symmetry, common-centroid and proximity groups solved against a PDK's spacing rules.

**Status: seed skeleton only.** This repository holds the plan, the clean-room
MIT licence boundary with its CI gate, and the Cargo workspace skeleton. There
is no engine code yet.

## Why build this

Matched analog layout is still mostly drawn by hand or scripted once per block and per PDK. [klayout-tools](https://github.com/2AMLogic/klayout-tools) already draws parameterized devices (`klt gen`) and composes blocks from an explicit plan (`klt gen-compose`), but someone has to write that plan. `analog-pcell` computes it: given a netlist, device footprints and constraints, it chooses positions, orientations, finger patterns and wire topology, so a block can be retargeted to another PDK by solving again instead of redrawing.

### What this repo does not do

It does not draw devices, write design-rule decks or run DRC and LVS. Those stay in `klayout-tools`. It does not place standard cells. That is [ariadne-pnr](https://github.com/2AMLogic/ariadne-pnr).

## The plan

1. **Constraint model and checker.** A deterministic JSON schema for devices, nets, footprints, spacing rules and constraints (symmetry axis and pairs, common-centroid groups, proximity, alignment, keep-outs), and a checker that says exactly which constraint a given placement breaks.
2. **Common-centroid and interdigitated pattern generator.** Unit-cell arrays for ratioed devices, with centroid error, dispersion and dummy placement reported for every pattern.
3. **Symmetry-constrained placer.** Simulated annealing over a published topological representation (sequence pair or B*-tree) with symmetry islands, a fixed seed and a bounded report of area, wirelength and constraint slack.
4. **Matched-net router.** Symmetric and length-matched wiring over the placed devices, with width chosen from a current budget and resistance mismatch reported for each pair.
5. **`klayout-tools` plan emission and retargeting.** Emit a `klt gen-compose` plan, check the result with `klt drc` and `klt lvs` run as external programs, and solve one circuit (a five-transistor OTA) on `gf180mcu`, `sky130` and `sg13g2` from one constraint file.

## Correctness

Every module is tested against cases with known exact answers and checked
differentially against exhaustive enumeration on small cases, closed-form centroid and gradient results, and KLayout DRC/LVS through the `klt` command line, run strictly as an external black-box program. No oracle source code is shared.

## Licence

MIT. See [`LICENSE`](LICENSE) and [`CONTRIBUTING.md`](CONTRIBUTING.md).
