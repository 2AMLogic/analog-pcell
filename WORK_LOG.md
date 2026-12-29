# Work Log

Chronological record of completed work in this repository, maintained by the Guide role.

Entries are grouped by date, newest first. Each entry references the merged PR or closed issue.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

## Archives

## Entries

### 2026-12-29

- **PR #59**: Model via landing pads wider than the wire in the router and route checker
- **PR #58**: Try other net orders when an unpaired net finds no route
- **PR #55**: route: pin-aligned non-uniform track grid
- **PR #49**: Compact routed wires along with blocks (compact --routes)
- **Issue #56** (closed): Model via landing pads wider than the wire in the router and the route checker
- **Issue #57** (closed): Try other net orders when an unpaired net finds no route
- **Issue #53** (closed): Support pin-aligned non-uniform orthogonal track grids in analog-pcell route
- **Issue #47** (closed): Compact routed wires and channels along with blocks (analog-pcell compact --routes)

### 2026-12-28

- **PR #54**: Route unpaired nets in analog-pcell route (routing.route_unpaired)
- **PR #48**: feat: compact a legal placement and certify what holds its width and height
- **PR #45**: feat: hand the planner's routes to klt gen-compose as waypoints
- **PR #44**: feat: place, emit and verify the OTA on sg13g2
- **PR #43**: feat: choose wire width and via count from each net's current in the router
- **PR #42**: feat: place, emit and verify the OTA on gf180mcu
- **PR #35**: refactor: reuse the pattern fraction reducer for placement reports
- **Issue #52** (closed): Route unpaired nets in analog-pcell route so emit --routes covers complete circuits
- **Issue #11** (closed): Add 1-D/2-D constraint-graph compaction and X/Y critical-area-path attribution (analog-pcell compact)
- **Issue #38** (closed): Hand the planner's own routes to klt gen-compose as waypoints
- **Issue #40** (closed): Place, emit and verify the five-transistor OTA on sg13g2
- **Issue #39** (closed): Choose wire width from each net's current in the matched-net router
- **Issue #37** (closed): Place, emit and verify the five-transistor OTA on gf180mcu
- **Issue #34** (closed): Reuse the pattern fraction reducer for placement reports

### 2026-12-27

- **PR #32**: feat: verify the placed OTA with pin-anchored LVS
- **PR #29**: Assign pair orientations directly in the placer and remove its unused mirror cases
- **PR #27**: Emit a klt gen-compose request from a checked placement
- **Issue #31** (closed): Run `klt lvs` on the placed amplifier case and commit the result
- **Issue #28** (closed): Assign pair orientations directly in the placer and remove its unused mirror cases
- **Issue #25** (closed): Emit a `klt gen-compose` request from a checked placement

### 2026-12-26

- **PR #24**: Select block variants in the placer and judge placements by the selected shape
- **PR #22**: refactor: reduce each pattern pair's squared mismatch once
- **PR #20**: refactor: simplify the licence declaration check
- **PR #19**: Generate common-centroid and interdigitated unit-cell patterns with measured centroid error
- **PR #18**: Share local orientation geometry between the placer and the router
- **PR #17**: Reuse the placer's validated block index when checking its final candidate
- **PR #14**: Route symmetric net pairs as mirrored trees and report resistance mismatch
- **PR #13**: Place blocks under symmetry constraints with a seeded annealer over sequence pairs
- **Issue #23** (closed): Build the placement document once from the best annealing evaluation
- **Issue #21** (closed): Reuse reduced mismatch fractions in pattern reports
- **Issue #16** (closed): Share local point and rectangle orientation between the placer and router
- **Issue #15** (closed): Reuse validated input when checking the placer's final candidate
- **Issue #10** (closed): Support discrete footprint variants in the symmetry sequence-pair placer
- **Issue #7** (closed): Simplify the licence gate: drop the Perl prose-declaration grammar (operator decision)
- **Issue #6** (closed): Route symmetric net pairs as mirrored trees and report resistance mismatch
- **Issue #4** (closed): Place blocks under symmetry constraints with a seeded annealer over a sequence-pair representation
- **Issue #3** (closed): Generate common-centroid and interdigitated unit-cell patterns with measured centroid error
- **PR #8**: Define the placement problem document and check a placement against its constraints
- **Issue #2** (closed): Define the placement problem document and check a placement against its constraints

### 2026-12-25

- **PR #9**: Record the klt gen and gen-compose contract with a runnable five-transistor OTA case
- **PR #1**: chore(loom): Install Loom 0.20.165
- **Issue #5** (closed): Record the exact gen and gen-compose contracts this planner must emit, with a runnable five-transistor OTA case
