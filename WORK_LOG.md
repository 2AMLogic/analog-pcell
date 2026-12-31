# Work Log

Chronological record of completed work in this repository, maintained by the Guide role.

Entries are grouped by date, newest first. Each entry references the merged PR or closed issue.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

## Archives

## Entries

### 2026-12-31

- **PR #91**: refactor: reuse checked route geometry for compaction extents
- **Issue #88** (closed): Reuse checked output geometry for routed compaction extents

### 2026-12-30

- **PR #89**: route: derive the failure history from completed routes
- **PR #86**: pattern: compute constructive pair quotas from the original counts
- **PR #87**: fixtures: return rectangle indices from the drawn-route coverage check
- **PR #85**: emit: return a Connection from the path planner and remove Planned
- **PR #83**: Share the raster gap checker across routing tests
- **PR #84**: Borrow pin records and variant IDs in the placer
- **PR #82**: Remove the duplicate pattern example from the crate docs
- **Issue #41** (closed): Derive the router’s failure history from completed routes
- **Issue #50** (closed): Compute constructive pair quotas directly from the original counts
- **Issue #67** (closed): Return rectangle indices from the drawn-route coverage check
- **Issue #46** (closed): Return a Connection from the emit path planner and remove the duplicate Planned struct
- **Issue #72** (closed): Share one copy of the raster gap oracle and case support between the two route test files
- **Issue #51** (closed): Borrow pin records and variant IDs in the placer
- **Issue #60** (closed): Remove the duplicated pattern example from the crate documentation
- **Issue #36** (closed): Remove the unread footprint record from the hand-placed OTA case

### 2026-12-29

- **PR #80**: fixtures: tie and route the well and substrate taps in routed-ota-gf180mcu
- **PR #78**: route: judge the square a bend draws, and accept paths split at a layer change (#75)
- **PR #77**: fixtures: draw the sg13g2 five-transistor OTA with the planner's routes
- **PR #76**: fixtures: draw the gf180mcu five-transistor OTA with the planner's routes
- **PR #74**: fixtures: tie the wells and substrate of the gf180mcu OTA
- **PR #68**: route, check_routes: route through guard-ring openings
- **PR #66**: Place matched groups inside a guard ring: support encloses in the checker and the placer
- **PR #65**: fixtures: draw the sky130 five-transistor OTA with the planner's own routes
- **Issue #79** (closed): fixtures: tie and route the well and substrate taps in routed-ota-gf180mcu
- **Issue #75** (closed): Route check misses the metal square at wire bends; drawn-path check rejects splits at mid-wire layer changes
- **Issue #71** (closed): Draw the sg13g2 five-transistor OTA with the planner's own routes and pass DRC and LVS
- **Issue #70** (closed): Draw the gf180mcu five-transistor OTA with the planner's own routes and pass DRC and LVS
- **Issue #69** (closed): Tie the wells and substrate of the gf180mcu OTA so LVS checks the bodies
- **Issue #73** (closed): Route, emit, and shape-verify the five-transistor OTA with planner routes on gf180mcu and sg13g2
- **Issue #63** (closed): Route and independently check wires through guard-ring openings
- **Issue #62** (closed): Place matched groups inside a guard ring: support encloses in the checker and the placer
- **Issue #61** (closed): Draw the five-transistor OTA with the planner's own routes on sky130 and pass DRC and LVS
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
