# analog-pcell

A from-scratch, MIT-licensed Rust library and CLI that turns an analog netlist and its matching constraints into a placement and routing plan: symmetry, common-centroid and proximity groups solved against a PDK's spacing rules.

**Status: early.** Steps 1 to 5 of the plan below exist in first forms: the
problem and placement documents and the checker; a generator of
common-centroid and interdigitated unit-cell patterns that measures the
centroid offset, dispersion and gradient residuals of every pattern exactly;
a symmetry-aware placer over sequence pairs, which also selects among the
shapes a block offers and searches small problems exactly; a matched-net
router that mirrors each declared net pair about its axis, reports each
net's resistance and each pair's mismatch, and has its routes checked by
code separate from the router; and an emitter of `klt gen-compose` requests
from a placement the checker accepts, which with `--routes` hands the
router's routes to `klt` as the paths it draws. The five-transistor OTA is
placed, emitted and verified on `sky130`, `gf180mcu` and `sg13g2` from one
constraint document, and an input pair with a split tail is placed, routed
and verified on `sky130` with the planner's own routes, as is the same pair
over one four-pin tail net, routed with the landing pads `klt` draws. A compactor shrinks a
legal placement and certifies which constraints hold its width and height; it
can stretch that placement's routes with it.

```sh
cargo run -p analog-pcell -- check \
  --problem analog-pcell/tests/fixtures/symmetry/problem.json \
  --placement analog-pcell/tests/fixtures/symmetry/fail.json

cargo run -p analog-pcell -- place \
  --problem analog-pcell/tests/fixtures/place/problem.json --seed 7 --moves 20000

cargo run -p analog-pcell -- compact \
  --problem analog-pcell/tests/fixtures/compact/ota/problem.json \
  --placement analog-pcell/tests/fixtures/compact/ota/placement.json

cargo run -p analog-pcell -- compact \
  --problem analog-pcell/tests/fixtures/compact/channel/problem.json \
  --placement analog-pcell/tests/fixtures/compact/channel/placement.json \
  --routes analog-pcell/tests/fixtures/compact/channel/routes.json

cargo run -p analog-pcell -- pattern \
  --request analog-pcell/tests/fixtures/pattern/request.json

cargo run -p analog-pcell -- route \
  --problem analog-pcell/tests/fixtures/route/problem.json \
  --placement analog-pcell/tests/fixtures/route/placement.json

cargo run -p analog-pcell -- emit \
  --problem fixtures/placed-ota/problem.json --placement placement.json \
  --setup fixtures/placed-ota/compose-setup.json --output compose-request.json

cargo run -p analog-pcell -- emit \
  --problem fixtures/routed-pair/problem.json --placement placement.json \
  --setup fixtures/routed-pair/compose-setup.json --routes routes.json \
  --output compose-request.json
```

`check` prints a JSON report of each broken constraint and exits with status
1. `place` searches for a placement with a fixed seed and a move budget, and
reports its area, wirelength, dead space and the checker's verdict; it returns
a placement only when the checker finds it satisfied, and otherwise says
whether the problem was proved infeasible or the budget ran out. `pattern`
fills an array of unit cells for ratioed devices, searching small arrays
exhaustively and building larger ones from pairs of cells symmetric about
the centre, and reports for every device and pair the centroid offset, the
dispersion and the residuals under unit linear and quadratic gradients as
exact fractions. `route`
wires each declared net pair about its symmetry axis as mirror images when
the pins allow it, and otherwise routes the two nets apart and says so; it
sizes each net's wires and vias from its current, and reports the width and
length per layer, the via count and the resistance of every net, the
resistance mismatch of every pair, and a separate checker's verdict on
widths, vias, shorts, spacing and opens. `emit` writes a `klt gen-compose` request with
explicit origins in micrometres for a placement the checker accepts, and
refuses, naming it, anything the request cannot carry; given the routes
document, it checks the routes, then writes each as the path `klt` draws.
The document formats, what each check measures,
the placer's guarantees, the router's and what a pattern measures are in
[`docs/formats.md`](docs/formats.md).

## Why build this

Matched analog layout is still mostly drawn by hand or scripted once per block and per PDK. [klayout-tools](https://github.com/2AMLogic/klayout-tools) already draws parameterized devices (`klt gen`), records matching intent as a layout plan (`klt.layout_plan.request/1`) and composes blocks at given origins (`klt gen-compose`), but someone has to choose the arrangement and the origins. `analog-pcell` computes them: given a netlist, device footprints and constraints, it chooses positions, orientations, finger patterns and wire topology, so a block can be retargeted to another PDK by solving again instead of redrawing.

### What this repo does not do

It does not draw devices, write design-rule decks or run DRC and LVS. Those stay in `klayout-tools`. It does not place standard cells. That is [ariadne-pnr](https://github.com/2AMLogic/ariadne-pnr).

## The plan

1. **Constraint model and checker.** Read matching intent from `klayout-tools`' published layout-plan format, add only what a solver needs beyond it (footprints, spacing rules, symmetry axes, proximity, keep-outs) in a deterministic JSON document, and provide a checker that says exactly which constraint a given placement breaks.
2. **Common-centroid and interdigitated pattern generator.** Unit-cell arrays for ratioed devices, with centroid error, dispersion and dummy placement reported for every pattern. A first form exists: [`docs/formats.md`](docs/formats.md) §Patterns.
3. **Symmetry-constrained placer.** Simulated annealing over a published topological representation (sequence pair or B*-tree) with symmetry islands, a fixed seed and a bounded report of area, wirelength and constraint slack.
4. **Matched-net router.** Symmetric and length-matched wiring over the placed devices, with width chosen from a current budget and resistance mismatch reported for each pair.
5. **`klayout-tools` plan emission and retargeting.** Emit a `klt gen-compose` request with explicit origins, check the result with `klt drc` and `klt lvs` run as external programs, and solve one circuit (a five-transistor OTA) on `gf180mcu`, `sky130` and `sg13g2` from one constraint file.

The `klt` fields step 5 reads and writes are recorded in
[`docs/klt-contract.md`](docs/klt-contract.md), with a runnable `sky130` case
whose block footprints are committed under
[`fixtures/`](fixtures/five-transistor-ota/), and solver-placed cases on
`sky130`, `gf180mcu` and `sg13g2` that
[`scripts/klt-emit.py`](scripts/klt-emit.py) carries from `place` through
`klt gen-compose`, `klt drc` and `klt lvs`. The three take their symmetry
axes and nets from one document,
[`fixtures/placed-ota.shared.json`](fixtures/placed-ota.shared.json), and
differ only in what the process changes, including, on `gf180mcu`, the tap
pads that tie the wells and substrate. A further case,
[`routed-pair`](fixtures/routed-pair/), goes from `place` and `route`
through `emit --routes` to the same three `klt` stages, so the planner's
routes are the ones drawn, and [`routed-ota`](fixtures/routed-ota/),
[`routed-ota-gf180mcu`](fixtures/routed-ota-gf180mcu/) and
[`routed-ota-sg13g2`](fixtures/routed-ota-sg13g2/) do the same for the
five-transistor OTA on `sky130`, `gf180mcu` and `sg13g2`; the `gf180mcu` one
ties the wells and substrate with the planner's routes, and the `sg13g2` one
does not tie them.

## Correctness

Every module is tested against cases with known exact answers and checked
differentially against exhaustive enumeration on small cases, closed-form centroid and gradient results, and KLayout DRC/LVS through the `klt` command line, run strictly as an external black-box program. No oracle source code is shared.

## Licence

MIT. See [`LICENSE`](LICENSE) and [`CONTRIBUTING.md`](CONTRIBUTING.md).
