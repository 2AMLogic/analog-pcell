# Documents, checks, placement, routes and patterns

`analog-pcell check` judges a **placement** against a **problem**, which refers
to a `klayout-tools` **layout plan** for the matching intent.
`analog-pcell place` searches for a placement of the same problem.
`analog-pcell route` wires the net pairs the problem declares about their
symmetry axes (and, when the problem asks, every other net), and judges the
routes.
`analog-pcell compact` shrinks a legal placement and states what holds its
width and height.
`analog-pcell pattern` makes a unit-cell **pattern** for ratioed devices from a
**pattern request**, and measures it.
`analog-pcell emit` writes a `klt gen-compose` request for a placement the
checker accepts.

```sh
analog-pcell check --problem problem.json --placement placement.json
analog-pcell place --problem problem.json --seed 7 --moves 20000
analog-pcell route --problem problem.json --placement placement.json
analog-pcell compact --problem problem.json --placement placement.json
analog-pcell pattern --request request.json
analog-pcell emit --problem problem.json --placement placement.json --setup compose-setup.json --output compose-request.json
```

| Exit status | Meaning |
| --- | --- |
| 0 | `check`: every checked constraint holds. `place`: a placement was returned. `compact`: the placement was compacted. `route`: every pair was routed and the route checker found no defect. `pattern`: a pattern was returned. `emit`: the request was written. The report is on standard output. |
| 1 | `check`: at least one constraint is broken. `place`: no placement was returned; the report says why. `compact`: the input placement breaks a constraint; the checker's report is on standard output. `route`: a net had no route, or the route checker found a defect. `emit`: the placement breaks a constraint; the checker's report is on standard output and no request is written. `pattern` never exits with 1. |
| 2 | The inputs could not be used. The error is on standard error. |

Complete examples are in
[`analog-pcell/tests/fixtures/`](../analog-pcell/tests/fixtures).

`emit` reads a fourth document, the **compose setup**, which carries what
`klt gen-compose` needs and the problem, its plan and the placement do not:
each block's `klt gen` response, the PDK variant, the routing plane, the
one-pin nets to label and the output cell. Its fields, the request it gives
and every input `emit` refuses are in
[`docs/klt-contract.md`](klt-contract.md).

## Conventions

- Every length and coordinate is an integer number of database units. `dbu_nm`
  states the unit in nanometres. The layout plan and `klt gen-compose` use
  micrometres, so a caller converts.
- Coordinates and distances are limited to 2^30 in magnitude (`twice_position`
  to 2^31), so all arithmetic is exact in 64 bits.
- Records, including each document itself, must be JSON objects, and `axis`,
  `edge`, `orientation` and `dummies` must be strings. Positional arrays and
  tagged objects are errors.
- A block is **rigid** or **variant-bearing**. A rigid block has `bbox` and
  may have `pins`. A variant-bearing block has a nonempty `variants` list and
  neither `bbox` nor `pins` of its own: a placement selects one of its
  shapes, which supplies the whole box and every pin. A block with both
  `bbox` and `variants`, or with `pins` and `variants`, is an error.
- A plan group whose `encloses` is nonempty is a **ring**: a rigid block that
  carries `ring`, the frame it draws around the groups it encloses
  ([Guard rings](#guard-rings-encloses-and-ring)).
- Unknown fields in the problem, placement and pattern request documents are
  errors. Errors name
  the document and the JSON path, for example
  `problem: blocks[1].colour: unknown field ...`.
- The layout plan belongs to `klayout-tools`
  (`klt.layout_plan.request/1`). Only `schema`, `device_groups[].id`,
  `encloses`, `orientation`, `rows` and `abutment` are read. Everything else is
  ignored, and the plan is not validated: `klayout-tools` does that.
  Both `schema` and `device_groups[].orientation` may be omitted. When
  supplied, each must be a JSON string. An explicit `null` is an error.
  `encloses` names other device groups of the same plan. An unknown member,
  one named twice, the ring itself, a ring (nested rings are not supported)
  and a block a second ring already claims are errors at the member's path.

## Problem document (`analog-pcell.problem/1`)

| Field | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | `"analog-pcell.problem/1"` |
| `dbu_nm` | yes | Database unit in nanometres, at least 1. |
| `layout_plan` | yes | Path of the layout plan, relative to the problem file. |
| `blocks[]` | yes | Exactly one per `device_groups[].id` of the plan: a rigid footprint, or the shapes a placement selects from. |
| `blocks[].id` | yes | The device group id. |
| `blocks[].bbox` | when `variants` is absent | `{x0, y0, x1, y1}` in the block's local frame, with `x0 < x1` and `y0 < y1`. It need not start at `(0, 0)`. A rigid block has this and no `variants`; a block with `variants` has none of its own. |
| `blocks[].variants[]` | no | The shapes a block may take in place of `bbox` and `pins`. A nonempty list makes the block variant-bearing, and every placement entry for it then names one. A present, empty list is a rigid block and needs `bbox`. |
| `blocks[].variants[].variant_id` | yes | Nonempty, and unique within the block. A placement names it to select the shape. |
| `blocks[].variants[].bbox` | yes | As `blocks[].bbox`, for this shape. |
| `blocks[].variants[].pins[]` | no | As `blocks[].pins[]`, for this shape. Nets name pins, so every variant of a block offers every pin a net names on it, with its `layer` when `routing` is present. |
| `blocks[].variants[].params` | no | The generator parameters that drew the shape, as a JSON object. Metadata: nothing reads it. The selected `variant_id` lets a caller recover it from the problem. |
| `blocks[].obstructs[]` | when `routing` is present | Routing layers the block draws on. A wire on one of them may not enter the block's bounding box, kept that layer's `spacing` away. `[]` when the block draws on neither; absent otherwise. The box is that of the selected shape. |
| `blocks[].ring` | for a ring | `{wall, clearance, openings}`: the frame the block draws around the groups its plan entry `encloses`. An error on a block whose plan entry encloses nothing, and on a block with `variants`: a ring is rigid. |
| `blocks[].ring.wall` | yes | Thickness of each of the four walls, from 1 to 2^30, leaving a cavity of positive area inside `bbox`. |
| `blocks[].ring.clearance` | yes | Least gap between a member's bounding box and the inner face of the walls, from 0 to 2^30, leaving room for a member inside the cavity. |
| `blocks[].ring.openings[]` | no | `{side, start, end}`: a gap through one wall, where a wire may later pass. `side` is `left`, `right`, `bottom` or `top`. `start` and `end` give its extent along that wall in the block's local frame: `y` on the left and right walls, `x` on the bottom and top walls. It lies within the span of the wall that faces the cavity, from `wall` inside one end of the `bbox` to `wall` inside the other, so that the corners stay solid, with `start < end`, and two openings on one wall do not overlap. At most 32. An opening is for wires: `route` and `check_routes` read it ([Guard rings in routing](#guard-rings-in-routing)). It gives a device nothing: none may occupy the frame or leave the cavity through one. |
| `blocks[].pins[]` | no | `{name, x, y, layer}` in the same frame, for a rigid block only. The placer measures their wirelength; no placement check uses them. `layer` names a routing layer and is needed on every pin of a net when `routing` is present. |
| `min_spacing` | no (0) | Required gap between any two blocks. |
| `spacings[]` | no | `{a, b, min}`: replaces `min_spacing` for that pair, in either order. `min: 0` allows abutment. It applies between a ring and the blocks outside it, and among a ring's members. Between a ring and one of its own members it is an error: the ring's `clearance` governs that gap. |
| `symmetry_axes[]` | no | `{id, axis, pairs, self_symmetric}`. `axis` is `"vertical"` or `"horizontal"`; `pairs` is a list of `{a, b}`; `self_symmetric` is a list of block ids. A block appears at most once per axis. The two blocks of a pair are both rigid or both variant-bearing, with the same set of `variant_id`s: a pair selects one shape for both. Every member of an axis lies inside one ring or outside every ring: a pair split by a ring's wall, and an axis named for a ring itself, are errors. So a ring holds a complete mirrored pair or a complete symmetry island, never half of one. |
| `proximity_groups[]` | no | `{id, blocks, max_gap}` with at least two blocks. |
| `alignments[]` | no | `{id, edge, blocks}` with at least two blocks. `edge` is `left`, `right`, `bottom`, `top`, `center_x` or `center_y`. |
| `keep_outs[]` | no | `{id, rect}`, the rectangle being in the placed frame. It applies to every block; for a ring, to its walls. |
| `outline` | no | `{x0, y0, x1, y1}`, the rectangle in the placed frame that every block must lie inside, a ring by its outer rectangle. It also bounds the placer's search for a proof that keep-outs leave no room. |
| `nets[]` | no | `{name, pins, current}` with at least two `pins`, each `{block, pin}` naming a declared pin of that block. A pin is on at most one net. No placement check uses them; the placer reports their wirelength. `current` is optional, at least 0: the whole current the net carries, in an integer unit the caller chooses. It sizes the net's wires when the problem routes (Width and vias, below). |
| `routing` | no | The router's setup, below. Absent when nothing is routed; `obstructs` and a pin's `layer` are then errors. |
| `routing.layers[]` | yes | Exactly two, the lower first: `{id, width, spacing, sheet_resistance, max_current_per_width}`. `width` is at least 1; `spacing` at least 0; `sheet_resistance` is in milliohms per square; `max_current_per_width` is optional, at least 1, the most current one database unit of width carries, in the nets' unit. Every layer needs it when any net has a `current`. A wire may run in either direction on either layer. |
| `routing.layers[].via_pad` | no | Side of the square landing pad a layer change draws on that layer: at least `routing.via.size`, and it may exceed the wire width. Absent, the via's square ([Routing](#routing), Landing pads). |
| `routing.via` | yes | `{size, resistance, max_current}`: the side of the via's square, at most each wire width; its resistance in milliohms; and `max_current`, optional and at least 1, the most current one via carries. Needed when any net has a `current`. |
| `routing.grid` | yes | `{pitch, x, y, pin_tracks}` places nodes at `(x + i * pitch, y + j * pitch)` for any integers `i` and `j`; `pin_tracks`, `false` when absent, adds tracks at the pins (Routing, Pin tracks). Each layer requires `pitch >= width + max(spacing, 1)` so wires on adjacent tracks stay apart even at zero spacing, and so does every routed net for its own width on each layer (Width and vias). |
| `routing.pairs[]` | no | `{a, b, axis}`: net `b` must mirror net `a` about the symmetry axis. A net is in at most one pair, and at most 128 pairs are declared. |
| `routing.max_order_attempts` | no | From 1 to 1024; needs `route_unpaired`. Turns on the search over unpaired net orders and bounds its attempts (Routing, Order search). Absent: no search. |
| `routing.reserve_pin_pads` | no | `true` keeps every other net clear, from the start, of the landing pads a routed net cannot avoid (Routing, Landing pads). Default `false`. |
| `routing.route_unpaired` | no | `true` routes every net in no pair too, after the pairs, in `nets[]` order; the problem then has at most 256 nets. Default `false`: only the nets of the pairs are routed. |

## Placement document (`analog-pcell.placement/1`)

| Field | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | `"analog-pcell.placement/1"` |
| `dbu_nm` | yes | Must equal the problem's. |
| `blocks[]` | yes | `{id, x, y, orientation, variant_id}` for every block, once. |
| `blocks[].variant_id` | for a variant-bearing block | The `variant_id` of the shape the block takes; it must be one of the block's. An error on a rigid block. An explicit `null` is not an omission. |
| `axes[]` | when the problem has axes | `{id, twice_position}` for every symmetry axis, once. |

`orientation` is `none` (default), `mirror_x` (negate x), `mirror_y` (negate y)
or `rotate_180`, as in `klt gen-compose`. A block is oriented about its local
`(0, 0)` and then translated by `(x, y)`. A variant-bearing block is
oriented about the local origin of the shape it selects, the same way.

`twice_position` is twice the axis coordinate, so that an axis on a half
database unit is exact. The axis position is part of the placement because a
solver chooses it. Without a stated position, moving one block of a lone pair
would only move the implied axis.

A ring is placed like any rigid block: one `x`, `y` and `orientation`, and
nothing else in the placement says that it is a ring. Its frame in the placed
layout follows from that entry and its `ring`.

### Guard rings (`encloses` and `ring`)

A guard ring is declared in two places. The layout plan says which groups a
group encloses; the problem's block for that group says what the ring looks
like. The enclosure is **flat**: the members are ordinary groups, no ring is
itself enclosed, and no group is enclosed twice.

- **Outer rectangle.** The ring block's `bbox`, oriented about its local
  origin and translated by its entry, like any block. All of it belongs to the
  ring and to its members: no other block may share area with it, whether it
  touches a wall from inside the cavity or sits wholly within it. Edge or
  corner contact from outside is refused too, even where the spacing is 0: a
  block outside the ring keeps a gap of at least 1, and the spacing rule
  decides whether that gap is enough.
- **Cavity.** The outer rectangle less `wall` on every side. The walls are
  the ring's material.
- **Members' rectangle.** The cavity less `clearance` on every side. Every
  enclosed block's placed bounding box lies inside it, whatever its
  orientation. The ring's clearance replaces `min_spacing` between the ring
  and a member; the members keep every constraint they have on one another
  and on the blocks outside the ring.
- **Symmetry.** An axis whose members a ring encloses lies across its cavity:
  a vertical axis has `2 × cavity.x0 <= twice_position <= 2 × cavity.x1`, a
  horizontal one the same on `y`.
- **Keep-outs and outline.** A keep-out may lie in the cavity, where no wall
  is: only the walls must clear it. The outer rectangle must lie inside the
  outline.
- **Openings.** `{side, start, end}` in the block's local frame, turned with
  the block: a `mirror_x` ring has its `left` opening on its placed right
  wall. They reserve access for wires and change nothing a device is judged by.

The complete example is
[`analog-pcell/tests/fixtures/ring/`](../analog-pcell/tests/fixtures/ring).
The plan encloses three groups:

```json
{"schema": "klt.layout_plan.request/1", "device_groups": [
  {"id": "guard", "encloses": ["left", "right", "tail"]},
  {"id": "left"}, {"id": "right"}, {"id": "tail"}, {"id": "cap"}]}
```

The ring is 300 × 200 with walls of 10, a clearance of 5 and two openings; the
pair `left`, `right` mirrors about a vertical axis, and `cap` is outside the
ring (`ring/problem.json`):

```json
{"schema": "analog-pcell.problem/1", "dbu_nm": 1, "layout_plan": "plan.json",
 "blocks": [
  {"id": "guard", "bbox": {"x0": 0, "y0": 0, "x1": 300, "y1": 200},
   "ring": {"wall": 10, "clearance": 5, "openings": [
     {"side": "left", "start": 80, "end": 120}, {"side": "top", "start": 140, "end": 160}]}},
  {"id": "left", "bbox": {"x0": 0, "y0": 0, "x1": 100, "y1": 50}},
  {"id": "right", "bbox": {"x0": 0, "y0": 0, "x1": 100, "y1": 50}},
  {"id": "tail", "bbox": {"x0": 0, "y0": 0, "x1": 80, "y1": 40}},
  {"id": "cap", "bbox": {"x0": 0, "y0": 0, "x1": 60, "y1": 60}}],
 "min_spacing": 5,
 "symmetry_axes": [{"id": "diff", "axis": "vertical", "pairs": [{"a": "left", "b": "right"}]}]}
```

A placement the checker accepts (`ring/pass.json`; the pins are omitted here):

```json
{"schema": "analog-pcell.placement/1", "dbu_nm": 1,
 "blocks": [
  {"id": "guard", "x": 65, "y": 0},
  {"id": "left", "x": 80, "y": 15},
  {"id": "right", "x": 285, "y": 15, "orientation": "mirror_x"},
  {"id": "tail", "x": 80, "y": 70},
  {"id": "cap", "x": 0, "y": 0}],
 "axes": [{"id": "diff", "twice_position": 365}]}
```

The ring's entry gives its frame: the outer rectangle 65..365 × 0..200, the
cavity 75..355 × 10..190 and the members' rectangle 80..350 × 15..185. `left`
lies at 80..180 × 15..65 and `right`, mirrored, at 185..285 × 15..65: both
touch the members' rectangle, which is exactly the clearance, and their
doubled centres sum to 365, the axis at x = 182.5, inside the cavity. `tail`
is at 80..160 × 70..110. `cap` lies at 0..60 × 0..60, 5 from the ring's outer
rectangle. The opening on the local left wall spans y 80..120 at x 0..10,
which the entry puts at x 65..75; the one on the top wall spans x 205..225 at
y 190..200. The same ring with `orientation: "mirror_x"` and `x = 365` covers
the same outer rectangle, and its left opening is then on the placed right
wall, x 355..365.

## Checks

All checks use each block's placed bounding box: for a variant-bearing block, that of the shape its entry selects. A
variant-bearing member of a ring is held to the members' rectangle by the shape it selects.

| Kind | Rule | `quantity` |
| --- | --- | --- |
| `overlap` | No two blocks share area. Touching edges or corners is not overlap. A ring takes part by its outer rectangle, against every block but its own members. | `overlap_area` |
| `spacing` | The gap is at least the pair's minimum. The gap is the larger of the horizontal and vertical separations, 0 when touching. It never exceeds the Euclidean distance, so it is the stricter rule at corners. An overlapping pair has a gap of 0, so with a positive minimum it is reported as both `overlap` and `spacing`; with a minimum of 0, as `overlap` only. A ring and the blocks outside it are a pair; a ring and one of its members are not, and the ring's `clearance` stands in for that gap. | `gap` |
| `symmetry`, pair | The two blocks select the same `variant_id`: `measured` is the id `b` selects and `required` the id `a` does, both as strings; a rigid pair selects nothing and has no `variant` entry. Then, for a vertical axis: the doubled x centres of `a` and `b` sum to `2 * twice_position`; their y centres, widths and heights are equal; and `b` is oriented as the mirror image of `a`. A horizontal axis swaps x and y. | `variant`, `twice_center_sum`, `twice_center_offset`, `width_difference`, `height_difference`, `orientation` |
| `symmetry`, self | The doubled centre across the axis equals `twice_position`. Any orientation is allowed. | `twice_center` |
| `proximity` | The gap (as for `spacing`) between every two members is at most `max_gap`. | `gap` |
| `alignment` | Every block's named edge or centre is on the same line as the first block's. Centres are compared doubled. | `edge_position`, `twice_center_position` |
| `keep_out` | No block shares area with the rectangle. Touching is allowed. A ring is judged by its walls: the area it shares less the area its cavity shares. | `overlap_area` |
| `outline` | Every block lies inside the rectangle. | `outside_area` |
| `enclosure` | For each ring, in the plan's order: every block the plan says it encloses lies inside the members' rectangle, cavity less `clearance`; no other block shares area with the outer rectangle, from within the cavity as much as across a wall; and a symmetry axis of its members lies across the cavity. A member that straddles a wall and a member outside the ring altogether are the same defect: the area outside the members' rectangle. | `outside_area` for a member, `overlap_area` for another block that shares area, `gap` (`at_least` 1) for one that only touches, `twice_axis_position` for an axis, `at_least` or `at_most` the cavity's doubled edge |

## Report (`analog-pcell.check/1`)

```json
{
  "schema": "analog-pcell.check/1",
  "satisfied": false,
  "violation_count": 1,
  "max_violations": 100,
  "violations": [
    {
      "kind": "symmetry",
      "constraint": "diff",
      "blocks": ["left", "right"],
      "quantity": "twice_center_sum",
      "measured": 442,
      "relation": "equal",
      "required": 440
    }
  ],
  "unchecked": []
}
```

`violations` lists at most `max_violations` entries; `violation_count` counts all
of them. They are grouped in the order overlap, spacing, symmetry, proximity,
alignment, keep-out, outline, enclosure, and follow document order within a
group. The same inputs give the same bytes. `relation` is `equal`, `at_least`
or `at_most`. `constraint` is absent for `overlap`, `spacing` and `outline`;
for `enclosure` it is the ring's id, and `blocks` names the member or the
other block, or every member of the axis.

An enclosure defect reads, for example:

```json
{
  "kind": "enclosure",
  "constraint": "guard",
  "blocks": ["tail"],
  "quantity": "outside_area",
  "measured": 40,
  "relation": "equal",
  "required": 0
}
```

`tail` is one unit too near the left wall: a strip 1 × 40 lies outside the
members' rectangle.

## Placer report (`analog-pcell.place/1`)

`analog-pcell place` runs a simulated annealing over sequence pairs and prints
one report. `--seed` defaults to 0 and `--moves`, the move budget, to 10 000.

```json
{
  "schema": "analog-pcell.place/1",
  "seed": 7,
  "moves": 20000,
  "moves_used": 2502,
  "outcome": {
    "status": "placed",
    "placement": {
      "schema": "analog-pcell.placement/1",
      "dbu_nm": 1,
      "blocks": [
        { "id": "left", "x": 0, "y": 60, "orientation": "none" },
        { "id": "right", "x": 240, "y": 60, "orientation": "mirror_x" },
        { "id": "tail", "x": 80, "y": 0, "orientation": "none" }
      ],
      "axes": [{ "id": "diff", "twice_position": 240 }]
    },
    "area": 26400,
    "wirelength": 325,
    "dead_space": 13200,
    "check": { "schema": "analog-pcell.check/1", "satisfied": true }
  }
}
```

`outcome.status` is one of:

| Status | Meaning | Other fields |
| --- | --- | --- |
| `placed` | A placement the checker found satisfied. | `placement`, `area`, `wirelength`, `dead_space`, `check`; and, when a block has variants, `dead_space_fraction`, `packing_efficiency` |
| `infeasible` | Proved, without searching, that no placement satisfies the problem. | `cause` |
| `exhausted` | The search stopped before every constraint was met. No placement is returned. | `broken`, all kinds of constraint the best candidate still broke, in checker order even beyond the detail limit |
| `unsupported` | A constraint is outside the placer's model or the best candidate exceeds a document limit. | `cause` |

`area` is the area of the bounding box of every block, in square database
units; `dead_space` is that less the area of the blocks; `wirelength` is the
sum over nets of the half-perimeter of the bounding box of the net's pins,
each oriented with its block. A variant-bearing block counts, and its pins
are read, by the shape its entry selects. When the problem has a
variant-bearing block the outcome also carries two fractions, each
`{numerator, denominator}` in lowest terms with a positive denominator:
`dead_space_fraction` is `dead_space / area`, and `packing_efficiency` is the
area of the selected shapes over `area`. A rigid problem reports neither, and
its report is unchanged. The placement carries each selected `variant_id`,
with which a caller recovers the generator `params` from the problem.

`check` is the full `analog-pcell.check/1` report on `placement`. `moves_used` is at most `moves`: the search also stops
after an eighth of the budget without a new best. An empty floorplan uses
zero moves and passes through the checker. The same problem, seed and
budget give the same bytes on every platform: the search uses integer
arithmetic only. When a block has variants and the domain below is within
the work bound, the search is exact instead: it makes no moves, `moves_used`
is `0`, and `moves` does not bound it.

A `cause` is `{kind, ...}` with one of these kinds:

| Kind | Proof | Fields |
| --- | --- | --- |
| `no_legal_position` | The problem has an outline, and no orientation of any shape of the block fits inside it without covering a keep-out (for a ring: no position of its walls). A legal position can be slid left and down until a block's edge, or a ring's wall, meets the outline or a keep-out, so those contacts are tried exhaustively. Or the block is enclosed by a ring and no shape of it fits inside the ring's members' rectangle. | `block` |
| `pair_size` | The two blocks of the pair share no variant of one width and height, so their boxes can never mirror. | `axis`, `a`, `b` |
| `parity` | No choice of shapes gives the self-symmetric blocks of the axis one parity of extent across it, so no axis position is exact for all of them. | `axis` |
| `two_axes` | The block belongs to two symmetry axes. (`unsupported`) | `block`, `axes` |
| `coordinate_range` | The best candidate cannot be translated to keep every block origin within ±2^30 and every doubled axis within ±2^31, or a metric of the checker-approved placement exceeds the signed 64-bit report range. This describes the candidate only. (`unsupported`) | none |

### What the placer guarantees, and what it does not

- **Overlap, spacing and symmetry hold for every candidate** it measures. The
  blocks of one symmetry axis form an island: its half on one side of the
  axis is packed toward the axis, the other half is the exact mirror, and a
  self-symmetric block is centred to the unit. For an island of pairs alone,
  the placer chooses a whole or half database unit axis to minimise the
  island's width across the axis. Inside an island, every two members that
  are not a pair are held to the largest spacing declared between any of them.
- **The outline, keep-outs, proximity and alignment are a cost**, minimised
  before area and wirelength. The search minimises `area + w * wirelength`,
  where `w` is the mean block extent, once that cost is zero. The compacted
  packing cannot express every arrangement, for example centres of blocks of
  different heights on one line, or a block spread around a keep-out; a
  feasible problem can therefore end `exhausted`, with `broken` naming what
  was left. Only a `placed` outcome carries a placement, and the checker has
  found it satisfied.
- **Without an outline, keep-outs never make a problem infeasible**: there is
  always room farther out, and the search only pays for them.
- **Blocks are not rotated.** A block keeps orientation `none`, except the
  second block of a pair, which takes the mirrored orientation. Pins follow,
  those of the selected shape when the block has variants.
- **A ring is one item of the floorplan, of its outer rectangle**, and its
  cavity is a floorplan of its own: the members in no axis and the axes inside
  it are packed from the lower-left of the members' rectangle, so a member
  never touches a wall, and the axis of an island inside it lies within the
  cavity. The ring's gap to another item is the widest gap any of its members
  asks of that item's blocks, less the walls and the clearance behind which the
  members sit, and never less than 1, as nothing may touch a ring. `area` is the bounding box of the outer rectangles with every
  other block; `dead_space` counts the walls as the ring's material and the
  cavity as the members' room, so nothing is counted twice. A keep-out in the
  cavity and the members around it are a cost, as for any block, so a feasible
  problem there can end `exhausted`.

### Variants and the exact search

A block with `variants` is **variant-bearing**. Its shapes, and those of the
other variant-bearing blocks, are selected by the search:

- **Groups.** Each pair with variants is one group: its two blocks select the
  same `variant_id` and take the same orientation rule as a rigid pair. A
  variant counts for a pair only when both blocks offer it at one width and
  height; the group's shapes follow the order of `a`'s `variants`. Every
  other variant-bearing block, paired or centred or free, is a group of its
  own. The groups are ordered: each axis's pairs in axis then pair order,
  then the remaining variant-bearing blocks in block order.
- **Domain.** Every way the groups have of selecting a shape, with every
  sequence pair of the floorplan, of each island half and of each ring's
  cavity, as the seeded search moves them. With `n` items (the blocks in no
  axis and no ring, one per axis and one per ring), `m` half-items of an axis
  (its pairs and its centred blocks), `p` pairs on it and `c` items in a
  ring's cavity, the work is `(n!)² × ∏(m! × p!) × ∏(c!)² × ∏(shapes per
  group)` candidates. A selection under which the centred blocks of an axis differ
  in the parity of their extent across it has no legal candidate, since no
  axis position centres all of them, and is skipped.
- **Work bound.** At most 1 048 576 candidates (`MAX_EXACT_CANDIDATES`).
  Within it every candidate is measured and the best is returned, whatever
  `moves` says: `moves_used` is `0`. Beyond it the seeded search runs, with
  a change of a group's shape among its moves. A problem with no
  variant-bearing block always takes the seeded search, and its report is
  unchanged.
- **Objective.** One for the whole run, so that every selection is compared
  alike: the penalty first, then `area + w × wirelength`, where `w` is the
  mean over every shape a block may take of `(width + height) / 2`, rounded
  down and at least 1. For a rigid problem this is the mean block extent, as
  before.
- **Tie-break.** The first candidate of the least cost wins. Candidates run
  with the groups' selections outermost, the last group's shape varying
  fastest; then the floorplan's `x` sequence and its `y` sequence; then, for
  each axis in order, the half's sequence across the axis and the ranks of
  its pair items, the last varying fastest. Each sequence runs through its
  permutations in lexicographic order, the plain order first. The whole
  placement is not nudged: it is translated as every candidate is, its
  lower-left corner to the outline's, or to the origin; then each ring's
  cavity, its `x` sequence and its `y` sequence.
- **Outcome.** The checker judges the best candidate as for the seeded
  search: `placed`, or `exhausted` with `broken` naming what it still broke.
  The proofs of `pair_size`, `parity` and `no_legal_position` consider every
  shape a block may take before anything is searched.

## Compaction (`analog-pcell.compact/1`)

`analog-pcell compact` takes a problem and a placement the checker accepts and
prints a placement of the same topology whose bounding box has the least width
and the least height. A placement that breaks a constraint is not compacted.
With `--routes <file>` (in the library, `compact_routes`) it stretches the
placement's routes with it: see [Compacting routes](#compacting-routes).

### What is held fixed

- Every block keeps its orientation and variant.
- Every pair of blocks keeps **one** side: left, right, below or above. So
  does every block with each keep-out. The side is read from the input. Each
  axis has a room to spare, the separation on it less the required spacing
  (0 for a keep-out); the pair is held apart on the axis with more, on x when
  they tie. The result is the best for this choice. Another choice for a
  diagonal pair may allow a smaller box.
- Every guard ring keeps what it encloses, what it keeps out, and where its
  members' symmetry axis lies; see
  [Guard rings in compaction](#guard-rings-in-compaction).
- With those sides fixed, x and y share no constraint. Width is solved with x
  alone and height with y alone, and their order does not matter.

Constraints are those of the checker, which `compact` applies as inequalities:
spacings on the chosen side, symmetry, proximity (on both axes), alignments,
keep-outs, enclosure, the outline and the coordinate range. Symmetry ties a
pair to its axis, so the problem is an exact integer linear program, not a
longest path.

### Guard rings in compaction

A plan with a ring is compacted like any other, with the rows its frame asks
for ([Guard rings](#guard-rings-encloses-and-ring) defines the frame):

- Every block the ring encloses stays inside the outer rectangle inset by
  `wall + clearance` on all four sides (`ring_member`).
- A symmetry axis of those members stays across the cavity, in doubled
  coordinates (`ring_axis`).
- A keep-out the cavity holds in the input stays in the cavity
  (`ring_cavity`). Every other keep-out keeps the side of the whole outer
  rectangle it is on in the input, as for any block: it may touch a wall, and
  never covers one.
- A ring and a block it does not enclose are a pair, held on its chosen side
  by at least the greater of 1 and the pair's spacing: a ring may not even
  touch such a block, from within the cavity as much as across a wall. An
  opening is part of the wall here, because it gives a device nothing.
- A ring and a block it encloses are **not** a pair and keep no side: the
  frame states their relation instead.

With `--routes`, a ring obstructs by the solid stretches of its walls, as the
[route check](#guard-rings-in-routing) reads them, so a wire may lie in the
cavity or pass through an opening that holds it and the layer's spacing on
both sides. A wire or via keeps one side of each stretch.

### Which placement is returned

For each axis, in this order:

1. The least extent.
2. The least half-perimeter wirelength of the problem's `nets` at that extent,
   over every legal position. Blocks that hold the extent may still move if
   their coupling lets them.
3. The low edge of the box nearest the input's, the lower of two equally near.
   When the problem has no keep-out and no outline, and the input is well
   inside the coordinate range, this is the input's low edge.
4. Each block in the problem's order takes its least low edge. This is the
   tie-break.

The same inputs give the same bytes.

### Report

| Field | Meaning |
| --- | --- |
| `schema` | `"analog-pcell.compact/1"` |
| `placement` | The compacted `analog-pcell.placement/1`, blocks and axes in the problem's order. |
| `bbox_before`, `bbox_after` | `{x0, y0, x1, y1}` of the blocks; all 0 with no blocks. |
| `area_reduction_fraction` | `1 - area_after / area_before` as `{numerator, denominator}` in lowest terms. |
| `wirelength_before`, `wirelength_after` | Half-perimeter wirelength, as in the placer report. |
| `width`, `height` | The certificates, below. |
| `max_cases`, `max_terms` | 64 and 512, the listing limits of a certificate's `cases` and a case's `terms`. |
| `slack[]` | `{id, x, y}` per block in the problem's order. |
| `slack_count`, `max_slack_entries` | Number of blocks, and the listing limit, 64. |
| `routes` | Only with routes: what became of them, below. |

**Slack** is how far a block's low edge can move on an axis over all legal
positions that have the least extent and the reported low edge of the box.
Wirelength does not restrict it. Each block's range is taken alone, with every
other block free to follow. Blocks coupled by symmetry or another constraint
therefore each report the range, and cannot use it independently: two mirrored
blocks with slack 10 move toward or away from their axis together.

### Certificates

`width` is `{extent, case_count, truncated, cases}`; `height` likewise. A
certificate proves that no placement with the fixed sides is narrower, or
shorter, than `extent`, which the returned placement achieves. It is one
sufficient set of constraints, not every tight one.

A **term** is an inequality `left >= minimum` that every such placement obeys,
with a positive `coefficient`. Below, `p` is a block's low edge on the
certificate's axis, `s` its size on it, `L` and `R` the box's edges and `t`
twice the position of a symmetry axis.

| `kind` | `blocks`, other fields | Inequality |
| --- | --- | --- |
| `block_low` | `[a]` | `p(a) - L >= 0` |
| `block_high` | `[a]` | `R - p(a) >= s(a)` |
| `clearance` | `[a, b]`, `gap` | `p(b) - p(a) >= s(a) + gap`; `gap` is the pair's spacing, raised to 1 where one of them is a ring |
| `keep_out` | `[a]`, `constraint`, `side` | `side: high`: `-p(a) >= s(a) - k0`; `low`: `p(a) >= k1`, for a keep-out from `k0` to `k1` |
| `outline` | `[a]`, `side` | `low`: `p(a) >= o0`; `high`: `-p(a) >= s(a) - o1` |
| `coordinate_range` | `[a]` or `[]` with an axis `constraint`, `side` | The block's origin, or `t`, stays within the document limits |
| `symmetry_pair` | `[a, b]`, `constraint`, `sense` | Across the axis: `p(a) + p(b) - t = -s(a)`. Along it: `p(b) - p(a) = 0` |
| `symmetry_self` | `[a]`, `constraint`, `sense` | `2 p(a) - t = -s(a)` |
| `alignment` | `[reference, other]`, `constraint`, `sense` | `p(other) - p(reference)` = the difference of the two offsets of the aligned line |
| `proximity` | `[a, b]`, `constraint` | `p(a) - p(b) >= -(s(a) + max_gap)` |
| `ring_member` | `[member]`, `constraint` the ring, `side` | `low`: `p(m) - p(g) >= wall + clearance`; `high`: `p(g) - p(m) >= s(m) + wall + clearance - s(g)` |
| `ring_axis` | `[ring]`, `constraint` the axis, `side` | `low`: `t - 2 p(g) >= 2 wall`; `high`: `2 p(g) - t >= 2 (wall - s(g))` |
| `ring_cavity` | `[ring]`, `constraint` the keep-out, `side` | `high`: `-p(g) >= wall - k0`; `low`: `p(g) >= k1 + wall - s(g)`, for a keep-out of the cavity from `k0` to `k1` |
| `anchor` | `[]`, `sense` | `L` = the input's low edge; only when step 3 above holds it, since any placement can then be translated there |

An equality gives two inequalities: `sense: at_least` reads it as `>=`, and
`at_most` negates both sides.

With routes, a certificate has terms of further kinds. Their `blocks` is empty
and `shapes` names what they relate, by its place in the documents:
`pins[n][m]` (pin `m` of the problem's net `n`), `nets[i].segments[j]` and its
`.start` and `.end`, `nets[i].vias[j]` (of the routes), `blocks[i]` and
`keep_outs[i]` (of the problem). A `route_clearance` from a ring names one of
its walls, `blocks[i].walls[j]`: one per solid stretch, in the order the left
wall, the right, the bottom and then the top, each from the low end of the
`bbox` to its high end in the block's own frame with that wall's openings cut
out. A `route_exempt` names the block whose pin the via is on, always as
`blocks[i]` and never by a wall, whether or not the block is a ring.
A route coordinate is a further variable,
`{"kind": "route", "id": point}`, named by the first point that keeps it, pins
before segments before vias; a point kept with a pin has the pin's block's
`p` plus the pin's offset instead. Below, `lo` and `hi` are a shape's edges on
the certificate's axis, `c` a point's coordinate, and each inequality is
rounded up to whole units of its variables.

| `kind` | `shapes`, other fields | Inequality |
| --- | --- | --- |
| `route_span_low` | `[s]` | `lo(s) - L >= 0` |
| `route_span_high` | `[s]` | `R - hi(s) >= 0` |
| `route_clearance` | `[a, b]`, `gap` | `lo(b) - hi(a)` is at least `gap`, or half a unit between nets with a `gap` of 0 |
| `route_contact` | `[a, b]` | `hi(a) - lo(b)` stays positive, or at least 0 where the input only abuts |
| `route_order` | `[p, q]` | `c(q) - c(p) >= 1`, or 0 where the input has them equal |
| `route_outline` | `[s]`, `side` | `low`: `lo(s) >= o0`; `high`: `hi(s) <= o1` |
| `route_attach` | `[pin, pin]`, `sense` | The two pins stay level |
| `route_mirror` | `[p, q]`, `constraint`, `sense` | Across the axis: `c(p) + c(q) = t`. Along it: `c(p) = c(q)` |
| `route_exempt` | `[via, blocks[i]]`, `sense` | The via keeps its place from the low edge of the block's box, for a ring its outer rectangle |
| `route_range` | `[p]`, `side` | The coordinate of a segment end or via, wherever a block carries it, stays within the document limits |

`anchor` then takes the input's low edge of blocks, wires and vias.
`verify_compaction_routes` checks a report with routes: it rebuilds these
terms too (a `route_mirror` only between the segment ends or vias that the
mirrored routes match, never between pins), requires every block to keep its
orientation and variant and every matched end or via to stay the image of the
same one, and checks that the returned routes
are the input's wires and vias, pass the route check, keep everything under
[What is kept](#compacting-routes), give the stated lengths and pairs, and with
the blocks have the stated extents, boxes and area reduction. For a `redraw`
report it still checks the input routes, and that `corner_contact` is stated
exactly when they have one; it cannot confirm `check_failed`.
`verify_compaction` rejects a report with compacted routes.

A **case** is `{splits, proves, bound, term_count, terms}`. Multiply each
term, and each split, by its coefficient and add them:

- `proves: "extent"`: the left side is `R - L`, and the right side is `bound`.
  `R - L` is an integer, so `R - L >= ceil(bound)`, which is at least `extent`.
- `proves: "empty"`: the left side cancels to 0 and `bound` is positive, so no
  placement is in this case.

Usually there is one case with no splits. Integer positions can require more
than rounding: a self-symmetric block of odd width puts its axis on a half
unit, which can force a mirrored gap one unit wider than its spacing. The
proof then divides on integer bounds. A **split** is `{variable, sense, value,
coefficient}` and states that a block's `p - L`, a route point's `c - L`,
or an axis's `t - 2L` is `at_most` or `at_least` `value`. The cases form
a tree that covers every integer. At each fork they divide on one variable
into `<= v` and `>= v + 1`.

`truncated` is true when `case_count` exceeds `max_cases` or some
`term_count` exceeds `max_terms`; such a certificate proves nothing.
`verify_compaction` in the library checks a report against its inputs. It
rebuilds every inequality from the documents, sums each case in integers,
checks that the cases cover, and checks the returned placement against the
stated extents and the placement rules. For each pair of blocks and each
block paired with a keep-out, the required gap must hold on the side chosen
in the input, including sides absent from the certificate; and for each ring,
so must every enclosure: its members inside the cavity less the clearance,
their symmetry axis across the cavity, and a keep-out the cavity held still in
it. It shares no code with the solver. It does not check `slack` or `wirelength_after`.

### Limits

At most 64 blocks, 128 nets and 512 pins on nets. A larger problem is an input
error. A search that reaches 4096 branch nodes on one solve, or arithmetic
that leaves 128 bits, is an error with no placement.

Without routes, wires play no part: any routes drawn for the input placement
are stale for the output. There is no channel object, and none is sized.

### Compacting routes

The problem needs `routing`, and the routes must pass the
[route check](#route-check-analog-pcellroute_check1). Routes with a defect are
not compacted: the library returns `CompactError::RouteViolations`, and the
command prints the route check report and exits 1. Routes that cannot be
checked are an input error. In both cases there is no placement. At most 256
segments and via entries together are taken.

The routes are **stretched, not redrawn or rerouted**. Every net, segment and
via entry stays, with its layer, width and via count; only coordinates move.
No jog is added and no wire changes layer.

**What is kept.** These define the routes' topology, and the certificates are
minimal only for it:

- A **point** is a pin of a net, a segment's start or end, or a via. Points of
  one net at one position stay together. A segment's ends stay level. A point
  on a segment's centre line, on its layer, stays on it, between its ends. So
  a coordinate at a pin rides on the pin's block, and a straight wire between
  two pins holds their blocks level.
- A segment keeps a length of at least 1.
- Shapes of one net that are in contact stay in contact.
- A wire or via keeps **one** side of each shape it must stay away from:
  another net's wires, vias and pins on its layer (by the spacing, and by at
  least half a unit when the spacing is 0, as touching is a short), a block
  that obstructs its layer (by the spacing; a via at the block's own pin is
  exempt) and a keep-out. The side is chosen as for two blocks. A via is its
  landing pad on each layer, so what a `route_clearance` asks of two centres
  is what the layer that asks the most needs.
- A via that only that exemption lets be so near a block stays on the pin: it
  keeps its position relative to the block, on both axes. That is a via whose
  landing pad, on a layer where it is exempt, is nearer than the spacing to
  something solid of the block: its box, or a stretch of a ring's walls. A via
  at a pin that is clear without the exemption, as in an opening wide enough
  for it, is not held to the pin and keeps its side of each as any other via.
- Wires and vias stay inside the outline.
- A pair of `routing.pairs` whose input routes mirror each other stays
  mirrored about its axis. A pair that does not is not made to.

**Extent.** With routes compacted, `bbox_before`, `bbox_after`,
`area_reduction_fraction` and both certificates cover the blocks **and** every
wire and via square, or its larger landing pad, rounded out to whole units.
Pins are not counted.
`slack` also respects the routes. `wirelength_*` stays the half-perimeter
wirelength of the blocks' pins.

**Which routes are returned.** After step 2 of
[Which placement is returned](#which-placement-is-returned), the total length
of the segments is made least; and after step 4 each route coordinate takes,
in turn, its least value. A wire that nothing needs long, such as a dangling
stub, shrinks to length 1.

**`routes`** has one of two forms, told apart by `status`:

| `status` | Fields | Meaning |
| --- | --- | --- |
| `compacted` | `routes`, `net_count`, `max_nets`, `nets`, `pair_count`, `max_pairs`, `pairs` | `routes` is an `analog-pcell.routes/1` document in the input's order that passes the route check for `placement`. |
| `redraw` | `reason` | The routes must be redrawn: none are returned, and every other field is what `compact` gives without routes. The command exits 1. |

`reason` is `corner_contact`, when two shapes that must stay apart are held
apart by neither x nor y alone (as at a corner with a spacing of 0), or
`check_failed`, when the stretched routes did not pass the route check.

`nets` lists, per routed net, `{name, length_before, length_after}`, each
length a list of `{layer, length}`; at most `max_nets`, 128. `pairs` lists
each `routing.pairs` entry with both nets routed, as `{a, b, axis,
mirrored_before, mirrored_after}`; at most `max_pairs`, 64. Lengths that
change alter resistance, and with it the mismatch of a pair that is not
mirrored.

**The grid.** Returned coordinates and pins need not be nodes of the routing
grid, and the grid need not mirror about a moved axis. `route` may therefore
refuse the compacted placement, and `check_routes` does not require either.

## Routing

A problem with `routing` is routed by `analog-pcell route` over a two-layer
grid. The routed nets are those of `routing.pairs` and, with
`routing.route_unpaired`, every other net of `nets[]`.

With no pair and the flag
off there is nothing to route and the report is empty. The
outline is the routing region, so it is required: a node exists wherever the
widest wire any routed net draws fits inside it, and at most 262 144 nodes
per layer are allowed. Every pin on a net must be a node, and about every axis that has a pair the
grid must map onto itself, so that node `i` has a mirror image that is a
node; an axis on a half database unit needs a pitch and origin that allow
it. Each breach is an input error that names its path. Pin tracks lift both
demands.

### Guard rings in routing

`route` and `check_routes` take a ring's walls, not its bounding box, as its
obstacle. The walls are the frame of `ring.wall` inside the placed `bbox`,
less the openings, turned with the block.

- A wall obstructs the layers in the ring block's `obstructs`, and those
  only. Wires, vias and landing pads keep the layer's `spacing` from it, the
  ends of the walls at an opening included. So a straight wire of width `w`
  passes an opening on an obstructed layer when the opening is at least
  `w + 2 * spacing` wide, and the wire is centred that far inside it.
- The cavity is free, apart from whatever lies in it. An opening is a gap on
  every layer. Two openings that meet make one.
- As for any block, a via at one of the ring's own pins, on that pin's layer,
  is exempt from the ring.
- A mirrored pair is routed against the walls and their mirror images, so it
  uses an opening only as far as the image of that opening is open too. A
  pair that cannot is routed apart and reported with `mirrored: false`.

Limitations:

- The grid does not move to an opening. A wire passes only where a track
  runs through it with the clearance on both sides, and pin tracks add the
  pins' coordinates, not the openings'. A `no_route` therefore does not show
  that no route exists: `check_routes` accepts a hand-drawn route through an
  opening that lies between two tracks.
- `check_routes` identifies a ring by the `block` of an `obstructed` defect.
  A `no_route` names in `rings` the rings the net has to cross, not the cause.
- `emit` still refuses a ringed plan
  ([`docs/klt-contract.md`](klt-contract.md)). `compact` and `compact_routes`
  take one ([Guard rings in compaction](#guard-rings-in-compaction)).

**Pin tracks.** With `routing.grid.pin_tracks: true` the tracks are no longer
evenly spaced. The columns are the lattice's, the x of every pin of every net
(paired or not), and the image of every such column about every vertical axis
that has a pair, again and again until no new one appears; the rows likewise
with y and the horizontal axes. Only tracks on which a wire of the widest
width fits inside the outline are kept, so a pin outside them is still an
input error, as is a grid of more than 262 144 nodes per layer after the
tracks are added. Reflection therefore maps tracks to tracks exactly, on a
half database unit too. Two or more parallel axes may fill the whole outline
with tracks. The `pitch` requirement above still applies to the lattice.

Tracks may then be 1 dbu apart, so two rules replace adjacency:

- *Between nets.* A wire of a net may neither overlap, nor share an edge
  with, nor come closer than the layer's `spacing` to any pin (a square of
  the layer's width), wire, via or bend square of another net, each at its
  own width, with the gap measured as the route checker does (the larger of
  the x and y gaps). Wire ends stop at the node center. A layer change must
  clear obstacles on both layers across the full row of vias, which extends
  along x. Shared corners are allowed at `spacing: 0`. A mirrored route also
  keeps half the `spacing` from its axis, so that it clears its image. The
  square a drawn path fills where a horizontal and a vertical wire of the net
  meet is judged the same way: a path whose square at a bend would break the
  rule is discarded, the step into the bend is forbidden for that pin's
  search, and the search repeats, as under *Within a net* below.
- *Within a net.* A path is kept only if it leaves no hole narrower than the
  layer's `spacing` between facing edges or corners of its net's pins, wires
  and vias, and no two via rows that partly overlap. A path that does is
  discarded, the step that broke the rule is forbidden for that pin's search,
  and the search repeats, at most 256 times; then the net has no route. This
  can miss a clean route that exists. The route checker has no same-net rule
  and does not check this.

Without `pin_tracks`, and with no `via_pad`, the report is what it was
before either field existed.

**Landing pads.** `routing.layers[].via_pad` is the side of the square of
metal a layer change draws on that layer, centred on it. For a row of
`count` vias the pad is the union of one such square about each via:
`(count - 1) * via.size + via_pad` along x and `via_pad` along y. It is drawn
metal, and it is judged as such by the router, the
[route check](#route-check-analog-pcellroute_check1) and
[compaction](#compacting-routes): against other nets' wires, vias and pins,
keep-outs, obstructing blocks and the outline. It changes no resistance,
width or via count. Without the field the pad is the via's square.

- **At a pin** a pad is the same pad as in the middle of a wire. The one
  difference is the one the via's square already had: a pad at a block's own
  pin on a layer is not held away from that block on that layer. It is held
  away from everything else, other blocks and other nets' pins included.
- **On the uniform grid** the pitch need not hold a pad: its requirement is
  still on wire widths only. As soon as any layer states `via_pad` the router
  judges every move there as on pin tracks, by drawn rectangles, with both
  rules above, between nets and within a net. A pad that does not fit between
  two tracks therefore keeps other wires off the neighbouring one, or keeps
  the layer change from being made at that node.
- **Within a net** the pads take part in the rule above: none may leave a
  narrower hole than the spacing to the net's own pins, wires or other pads,
  and pads of two different layer changes may not partly overlap.

By default the router does not set room aside for the pad a net not yet routed
will need at its pins, so the order of the nets matters more with pads than
without, and two nets can each leave the other no place for one, in either
order.

**Reserved pin pads.** With `routing.reserve_pin_pads: true` the router takes
the pads it cannot avoid as metal from the start. A pin that lies inside its
own block's box, widened by the layer's `spacing`, on a layer the block
obstructs, is left through a via. So a routed net with such a pin, and pins on
more than one node, draws a pad there on both layers, and every other net keeps
`spacing` from it from the first pass on. A ring block's pins are not counted,
and neither is a layer change anywhere else, which the router still places net
by net. The field acts only where moves are judged at their drawn size, with
`pin_tracks` or a `via_pad`. It is off by default because it changes which
orders find routes, and so what the order search returns.

**Obstacles.** A wire or via square may not meet a keep-out on any layer.
A block that lists a layer in `obstructs` keeps wires on that layer
`spacing` away from its bounding box, that of its selected shape when it
has variants, except that its own pins on that layer remain reachable, and
only as a point: the route must leave such a pin through a via. A pin that
lies inside another block's widened box on its layer is not reachable, so
blocks with pins that close need a `spacing` of 0 on it. Pins count as
squares of their layer's wire width, whatever the width of their net's
wires, and belong to their nets, so no other net may pass through one. Any
earlier route is an obstacle for every later net.

**Width and vias.** A net's `current` is the whole net's: every segment of
it carries all of it, whatever branch of the tree it is on, and nothing is
split between branches. A pair is sized for the larger of its two nets'
currents, so both nets use the same widths and via counts even when their
currents differ or the pair is routed apart. On each layer a net's width is
the largest of the layer's own `width`, `ceil(current /
max_current_per_width)` and `count * routing.via.size`, where `count` is
`ceil(current / routing.via.max_current)`, at least 1: the least width that
carries the current, never below the layer's, and wide enough to hold the
row of vias at a layer change. The problem states no width step, so none is
assumed. A net without a `current` keeps the layers' widths and one via per
change. The limits come from the document; no process numbers are built in.

A `current` without `routing` is an error, and so is a net with a `current`
when a layer or the via has no limit, a width above 2^30, a via count above
4096, and, for a routed net, a width that with its layer's `max(spacing,
1)` exceeds the grid's `pitch`: each names the net's `current`, the last
saying how much width the pitch holds. Only the routed nets meet the
grid; a hand-drawn route of another net is judged by the checker at any
width. On the uniform grid each net sees the obstacles inflated by its own
wire width on each layer. On pin tracks the router checks each move at its
drawn dimensions as described above.

**Mirroring.** Pairs are routed in document order, `a` before `b`. When
every pin of `a` lies strictly on one side of the axis and `b`'s pins are
the mirror images of `a`'s, layer for layer, `a` is searched on that side of
the part of the grid that maps onto itself, against the obstacles **and
their mirror images**, and `b` is the exact mirror image of the result. The
symmetrised obstacles are what make `b` valid: whatever `a` avoids, `b`
avoids too, so a keep-out on one side costs both sides the same detour. The
same union can leave `a` no route where one side alone has one; then both
nets are routed on their own, and the pair is reported with
`asymmetry: "no_symmetric_route"`. The same happens when `a` has pins on
both sides of the axis (`crosses_axis`) or `b`'s pins do not mirror `a`'s
(`pins_differ`). An independently routed pair reserves its mirror images
too, so a later pair that mirrors about the same axis is still valid; it
may still find no room, and then it is routed apart as well.

**Unpaired nets.** With `routing.route_unpaired`, the nets in no pair are
routed after all the pairs, one at a time in `nets[]` order, over the whole
grid, against the real obstacles and every earlier route; on pin tracks the
rules above between nets and within a net apply to them too. They cannot change
a pair's route, so a mirrored pair stays mirrored. Within one pass an
earlier net never makes way for a later one.

**Order search.** `routing.max_order_attempts`, from 1 to 1024, lets `route`
try other orders of the unpaired nets when the pass in `nets[]` order finds no
route for one of them. The pairs' routes are kept as they are. A failure among
the pairs, or a `document_limit` in the first pass, ends the run without a
search.

An **attempt** is one pass over the unpaired nets in one order, from the board
as the pairs left it, up to the first net without a route (or with a route
over a document limit) or to the last net. The pass in `nets[]` order is
attempt 1, so a limit of 1 tries nothing else. A pass depends only on the nets
taken so far and their order, so an order that begins like a failed attempt, up
to and including its failing net, is skipped and not counted. The next order
is the failed one with the failing net moved to the front, or, when that is
known to fail, the first order by `nets[]` position that is not. A later
attempt succeeds only if it routes every net and passes the route check. No
order is attempted twice; `n` unpaired nets need at most `n!` attempts.

The report then has `order_search` beside `outcome`:

```json
"order_search": { "max_attempts": 120, "attempts": 2, "end": "routed", "order": ["n1", "vout", "vdd", "tail"] }
```

| `end` | Meaning |
| --- | --- |
| `routed` | `order` succeeded on attempt number `attempts`; `attempts: 1` means no search was needed, and then `check` is reported as without the search. |
| `attempt_limit` | The search is exhausted: `max_attempts` were made, none succeeded, and untried orders remain. Nothing is known about those. |
| `all_orders_failed` | Every order was attempted or skipped as above, and none gave this router a route that passes the check. It does not show that no route exists. |

`order_search` is absent without `max_order_attempts`, and when the run ends
before the first pass over the unpaired nets completes for another reason than
`no_route`. When the search fails, `cause` is that of attempt 1, with its
`after`. `order` is present only with `end: "routed"` and lists the unpaired
nets alone; the routes of `outcome` follow the pairs' in that order. To
**replay** it, permute the unpaired entries of `nets[]` into `order`, remove
`max_order_attempts`, and route the same placement: the routes are the same.

**The search.** Each net becomes a tree: its first pin starts it, and every
other pin is joined by a path of least resistance from the tree so far. A
track step costs its layer's sheet resistance times its length (the pitch,
without pin tracks) over the net's
width on it, and a layer change its via's resistance over the number of
vias at it, in parallel; all costs are held exactly as scaled integers.
Among equal-cost paths the search settles the lower layer, then the lower
row, then the lower column first. A net that finds no path when its turn
comes fails the whole run; `after` names the nets routed before it, because
another order might have succeeded (Order search tries them).

**Resistance.** A wire's resistance is its layer's `sheet_resistance` times
its length over the net's width on it; a layer change adds its via's
`resistance` divided by the number of vias at it. A tree has no single path
resistance, so a net's `resistance_uohm` is the sum over every wire and
layer change of its route, in microhms, rounded half up from the exact
value. A pair's mismatch is the absolute difference of the two sums, rounded
the same way; it is exactly 0 for a mirrored pair. A pair that is not
mirrored is flagged even when its mismatch is 0.

## Routes document (`analog-pcell.routes/1`)

The router's geometry, and the form a hand-drawn route takes for the route
checker.

| Field | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | `"analog-pcell.routes/1"` |
| `dbu_nm` | yes | Must equal the problem's. |
| `nets[]` | yes | At most one per net of the problem: `{name, segments, vias}`. |
| `nets[].segments[]` | no | `{layer, x0, y0, x1, y1, width}` in the placed frame: a horizontal or vertical line with `x0 <= x1` and `y0 <= y1`, not a point. The wire has `width` about the line, at least 1, and no cap beyond its ends; absent, the layer's `width`. The router states it only when it differs from the layer's. |
| `nets[].vias[]` | no | `{x, y, count}`: one layer change at `(x, y)` with `count` via squares, 1 when absent and at most 4096. Each is a square of `routing.via.size` on both layers; the squares sit side by side in a row along x about the point, touching their neighbours, and carry the current in parallel. A point repeated in `vias[]` is not a second via: each entry is judged on its own `count`. |

Each net may have up to 4096 segments and 4096 layer changes. The checker
rejects a routes document that exceeds either limit. The router reports
`document_limit` if a tree it builds exceeds either limit.

`analog-pcell emit --routes` reads a routes document and hands each route to
`klt gen-compose` as paths between the pins of its net, after the route
checker has judged it; what it carries and what it refuses is in
[`klt-contract.md`](klt-contract.md), The planner's routes.

## Route report (`analog-pcell.route/1`)

```json
{
  "schema": "analog-pcell.route/1",
  "max_not_routed": 256,
  "outcome": {
    "status": "routed",
    "routes": {
      "schema": "analog-pcell.routes/1",
      "dbu_nm": 1,
      "nets": [
        {
          "name": "dl",
          "segments": [{ "layer": "m2", "x0": 90, "y0": 20, "x1": 90, "y1": 100 }],
          "vias": [{ "x": 90, "y": 20 }, { "x": 90, "y": 100 }]
        },
        {
          "name": "dr",
          "segments": [{ "layer": "m2", "x0": 130, "y0": 20, "x1": 130, "y1": 100 }],
          "vias": [{ "x": 130, "y": 20 }, { "x": 130, "y": 100 }]
        }
      ]
    },
    "nets": [
      {
        "name": "dl",
        "length": [{ "layer": "m1", "length": 0 }, { "layer": "m2", "length": 80 }],
        "vias": 2,
        "resistance_uohm": 2400000
      },
      {
        "name": "dr",
        "length": [{ "layer": "m1", "length": 0 }, { "layer": "m2", "length": 80 }],
        "vias": 2,
        "resistance_uohm": 2400000
      }
    ],
    "pairs": [
      {
        "a": "dl",
        "b": "dr",
        "axis": "diff",
        "mirrored": true,
        "asymmetry": null,
        "resistance_mismatch_uohm": 0
      }
    ],
    "check": {
      "schema": "analog-pcell.route_check/1",
      "satisfied": true,
      "defect_count": 0,
      "max_defects": 100,
      "defects": []
    },
    "not_routed": ["gates"],
    "not_routed_count": 1
  }
}
```

`outcome.status` is one of:

| Status | Meaning | Other fields |
| --- | --- | --- |
| `routed` | Every net of a pair, and with `route_unpaired` every net, was routed. | `routes`, `nets`, `pairs`, `check`, `not_routed`, `not_routed_count` |
| `failed` | Nothing is routed. | `cause` |

`routes` is a routes document with every routed net, in routing order: the
pairs' nets, then the unpaired ones. `nets` holds the same nets: `length` on each layer in layer order,
the number of via squares `vias`, and `resistance_uohm`; when the net or its
partner declares a `current`, also `width` on each layer in layer order, the
widths chosen for the pair, and `vias_per_change`, the via squares at each
of its layer changes. `pairs` follows
`routing.pairs`: `mirrored` says whether `b` is the exact mirror image of
`a`; when it is false, `asymmetry` is one of `crosses_axis`, `pins_differ`
and `no_symmetric_route` as described under Routing. `check` is the route
checker's verdict on `routes`. `not_routed` names the nets left unrouted,
those in no pair, in document order, at most `max_not_routed` of them;
`not_routed_count` counts all of them; with `route_unpaired` there are none. The same problem and placement give the same bytes on every
platform.

A problem without currents gives the report above, byte for byte. For a
pair sized at 20 dbu of met1 and 30 dbu of met2 with two vias at each
change, the first net above would instead be reported as

```json
{
  "name": "dl",
  "length": [{ "layer": "m1", "length": 0 }, { "layer": "m2", "length": 80 }],
  "vias": 4,
  "resistance_uohm": 1133333,
  "width": [{ "layer": "m1", "width": 20 }, { "layer": "m2", "width": 30 }],
  "vias_per_change": 2
}
```

with `80 * 50 / 30 + 2 * 1000 / 2` milliohms of met2 and vias, rounded half
up, and its route stating `"width": 30` on the met2 segment and
`"count": 2` on each of its two layer changes.

A `cause` is `{kind, ...}` with one of these kinds:

| Kind | Fields | Meaning |
| --- | --- | --- |
| `no_route` | `net`, `after`; `rings`, `ring_count` | No path joined the net's pins when its turn came, after the nets in `after` had taken theirs. Another order might have found one. When the net has some, but not all, of its pins inside the cavity of a ring that obstructs a routing layer, `rings` lists such rings in problem order, at most 16, and `ring_count` counts all of them; otherwise both are absent. |
| `document_limit` | `net` | The net's least-resistance tree has more segments or vias than a routes document holds. |

## Route check (`analog-pcell.route_check/1`)

`check_routes` in the library judges a routes document against the problem
it was drawn for; the router runs it on its own output and reports the
verdict as `check` above. It shares no code with the router. Every pin,
wire and via square is a rectangle, a wire at its stated width and a via
row as its landing pad on each layer (Routing, Landing pads), which without
`via_pad` is the `count` squares; the rules apply to every net in the routes document,
those of no pair included, and each net is sized by its own `current` or
its pair's larger one. Where a horizontal and a vertical wire of one net
meet on a layer, the square the drawn path fills about the meeting point is
a rectangle of its own, as a wire: the arms end flush, so one quadrant of it
is metal the arms do not draw. A square one wire alone covers adds nothing
and is left out. On one layer, two rectangles overlap, touch
along an edge of positive length, or are apart. A shared corner counts as
apart with a gap of zero.

| Kind | Rule | Fields besides the kind |
| --- | --- | --- |
| `short` | Shapes of two nets touch or overlap on a layer. Touching merges them. | `nets` in problem order, `layer` |
| `spacing` | Shapes of two nets on a layer are closer than the layer's `spacing`, without touching. | `nets`, `layer`, `measured` (the least gap), `required` |
| `open` | The pins of a routed net are not all connected through shapes that touch or overlap. | `net`, `pieces` (groups holding a pin; 1 is connected) |
| `keep_out` | A wire or via overlaps a keep-out. Touching is allowed. | `net`, `keep_out`, `layer` |
| `obstructed` | A wire overlaps the bounding box of a block that lists its layer, or for a ring one of its walls ([Guard rings in routing](#guard-rings-in-routing)), widened by the layer's `spacing`; or a via does, at a point that is not one of that block's pins on that layer. | `net`, `block`, `layer` |
| `outline` | A wire or via lies partly outside the outline; `area` is the area outside, a via counted once. | `net`, `area` |
| `width` | A wire on a layer is narrower than the layer's `width`, or than what the net's current needs there, as under Width and vias. | `net`, `layer`, `measured` (the narrowest wire), `required` |
| `via_count` | A layer change has fewer via squares in parallel than the net's current needs. | `net`, `measured` (the fewest at a change), `required` |

Defects are grouped in the table's order, then in problem order, one entry
per net pair and layer for `short` and `spacing` and per net and target for
the rest. `defects` lists at most `max_defects` entries; `defect_count`
counts all of them. Pins take part in `short` and `spacing` against any
wire or via, including the pins of nets in no pair; two pins alone are never
compared, and a net without a route is not checked for an open. A bend
square lies within the bounding box of its two wires, so an outline that
holds them holds it: it never adds to `outline`.


## Patterns

`analog-pcell pattern` fills an array of identical unit cells with the units
of ratioed devices so that the devices see as little as possible of a process
gradient over the array, and states how good the result is. It draws nothing:
the pattern is a matrix of marks, one per cell. In the library, `pattern`
makes a pattern and `measure` judges one drawn by hand with the same sums.
Nothing here is a claim about silicon mismatch; the measurements are moments
of the pattern in unit pitches.

### The array

A row count `r` from the request gives the array inside the dummies `r` rows
and the fewest columns that hold every unit, `ceil(units / r)`. Each cell
holds one unit of one device or nothing. `dummies` says what a cell without a
unit is, and what the rule adds around the array:

| `dummies` | A cell without a unit | Added cells |
| --- | --- | --- |
| `none` | empty, marked `.` | none |
| `fill` | a dummy, marked `#` | none |
| `ends` | a dummy | a column of dummies at each end of every row |
| `ring` | a dummy | a ring of dummies one cell wide around the array |

A dummy counts in no measurement and no device has a unit on one. The
devices take the marks `A` to `Z`, `a` to `z`, then `0` to `9`, in document
order, so a request names at most 62 devices. The matrix in the report has
one string per row, the top row first.

Positions are in unit pitches from the centre of the array, x to the right
and y up. Every coordinate is doubled, so that the centre of an array with an
even side is an integer: the cell of row `i` and column `j`, both counted
from zero at the bottom left, is at `(2j - (columns - 1), 2i - (rows - 1))`.
A border of dummies is symmetric, so it does not move the centre.

### What is measured

What a device sees of a field over the array is the mean of the field over
its units. With `X` and `Y` the doubled coordinates of a unit and `n` the
device's units:

| Quantity | Definition | Meaning |
| --- | --- | --- |
| centroid | `(ΣX / 2n, ΣY / 2n)`, less the array centre | The residual under unit linear gradients along x and y: a linear field has its mean over a device at the device's centroid. |
| dispersion | `Σ(X² + Y²) / 4n` less the squared length of the centroid | The mean squared distance of the units from their own centroid. |
| quadratic | `(ΣX² / 4n, ΣXY / 4n, ΣY² / 4n)` | The residual under unit quadratic gradients `x²`, `xy` and `y²`. |

For two devices the offset is the centroid of the first less that of the
second, and the quadratic residual is the difference of their `quadratic`
terms. A pair's `squared` is the squared length of its offset, in pitch²: the
square of the largest residual over every unit linear gradient `(a, b)` with
`a² + b² = 1`, since the difference of the two devices' means is
`a·dx + b·dy`. Its `quadratic_squared` is the sum of the squares of its three
quadratic terms, in pitch⁴: likewise the square of the largest residual over
every unit quadratic field `a·x² + b·xy + c·y²` with `a² + b² + c² = 1`. In a 2×2 cross-coupled pattern
`AB` over `BA`, `x²` and `y²` cancel between the devices and `xy` does not.

Every value is a fraction `{numerator, denominator}` in lowest terms with a
positive denominator, in pitches to the power its definition gives, so "exactly zero" is a
statement about integers. A pattern's `offset` is the largest `squared` over
its pairs, its `quadratic` the largest `quadratic_squared`; both are 0 for a
single device. Its `dispersion` is the largest dispersion of a device.

### How patterns are ranked and made

A pattern is better than another when, in this order, it has a smaller
`offset`, a smaller `quadratic`, a smaller `dispersion`, fewer cells, fewer
rows and fewer columns. Every row count from `rows.min` to `rows.max` gives
one array; each is filled, and the best result is returned. So a ratio that
cannot reach a zero offset, such as odd unit counts in a full even array, is
reported with the smallest offset found, never as an error.

The ways to place the units of an array, multiplied by its cells, bound the
work of trying them all, so an array is searched exhaustively while that
product is at most 20 000 000 (`max_exact_steps`); a twelve-cell array may
have about 1 600 000 ways. `method` says how the returned array was filled:

- `exact`: every way to place the units was tried. The cells are filled in
  the order the matrix reads and the devices are tried in document order, so
  among the patterns that tie on `offset`, `quadratic` and `dispersion` the
  one whose matrix reads first is returned. A partial filling is dropped as
  soon as two devices' centroids are provably too far apart to tie the best
  pattern, which never drops one that could.
- `constructive`: the array is past the limit below. Its cells are paired
  with their point reflection about the centre, and the pairs are filled from
  the centre outward. A
  device whose units are even takes whole pairs, so its centroid is exactly
  at the centre. A device whose units are odd needs one unit on its own; such
  units go to the devices with the fewest units first, one to the centre cell
  when the array has one, the others one cell each from the pairs nearest the
  centre, which displaces each by a fraction of a pitch. The remaining pairs
  are dealt to the device furthest behind its share of the pairs dealt so
  far, which spreads every device evenly from the centre outward, and within
  the pairs equally far from the centre a device takes one lying the other
  way about the centre from its last pair.

For arrays of up to twelve units the constructive pattern is compared with
exhaustive enumeration in `analog-pcell/tests/pattern.rs`, which records the
gap between the two. In the library, `Options` selects `Auto`, `Exact` or
`Constructive`; the command line uses `Auto`.

A pattern given to `measure` has the rows and columns of its own matrix. The
border its dummy rule adds must be dummies, every other cell without a unit
must be `.` under `none` and `#` otherwise, and every device must have
exactly its units; anything else is an error that names the cell.

### Pattern request document (`analog-pcell.pattern_request/1`)

| Field | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | `"analog-pcell.pattern_request/1"` |
| `devices[]` | yes | From one to 62: `{id, units}`. `id` is non-empty and unique; `units` is from 1 to 4096, and at most 4096 in all. |
| `rows` | yes | `{min, max}`, the row counts tried: `1 <= min <= max <= 4096`. |
| `dummies` | no (`none`) | `none`, `fill`, `ends` or `ring`, as above. |

The complete example of the committed report is
[`analog-pcell/tests/fixtures/pattern/request.json`](../analog-pcell/tests/fixtures/pattern/request.json):
devices of 1, 2 and 4 units, every row count from 1 to 4, and dummies to
fill.

## Pattern report (`analog-pcell.pattern/1`)

```json
{
  "schema": "analog-pcell.pattern/1",
  "method": "exact",
  "max_exact_steps": 20000000,
  "pattern": { "rows": 3, "columns": 3, "matrix": ["CB#", "CAC", "#BC"] },
  "offset": { "numerator": 0, "denominator": 1 },
  "quadratic": { "numerator": 3, "denominator": 1 },
  "dispersion": { "numerator": 2, "denominator": 1 },
  "devices": [
    {
      "id": "one", "mark": "A", "units": 1,
      "centroid": { "x": { "numerator": 0, "denominator": 1 }, "y": { "numerator": 0, "denominator": 1 } },
      "dispersion": { "numerator": 0, "denominator": 1 },
      "quadratic": { "xx": { "numerator": 0, "denominator": 1 }, "xy": { "numerator": 0, "denominator": 1 }, "yy": { "numerator": 0, "denominator": 1 } }
    }
  ],
  "pairs": [
    {
      "a": "one", "b": "two",
      "offset": { "x": { "numerator": 0, "denominator": 1 }, "y": { "numerator": 0, "denominator": 1 } },
      "squared": { "numerator": 0, "denominator": 1 },
      "quadratic": { "xx": { "numerator": -1, "denominator": 1 }, "xy": { "numerator": -1, "denominator": 1 }, "yy": { "numerator": -1, "denominator": 1 } },
      "quadratic_squared": { "numerator": 3, "denominator": 1 }
    }
  ]
}
```

The example shows the first device and the first pair of the committed
report; the whole of it is in
[`report.json`](../analog-pcell/tests/fixtures/pattern/report.json).

| Field | Meaning |
| --- | --- |
| `method` | `exact` or `constructive`, as above. |
| `max_exact_steps` | The limit that chose the method: the ways to place the units times the cells, 20 000 000. |
| `pattern` | `rows` and `columns` with the dummies, and `matrix`: one string per row from the top, a device's mark, `#` or `.` in every cell. |
| `offset` | The largest squared centroid offset between two devices, in square pitches. |
| `quadratic` | The largest squared quadratic residual between two devices, in pitch⁴. |
| `dispersion` | The largest dispersion of a device. |
| `devices[]` | The devices in request order: `id`, `mark`, `units`, `centroid`, `dispersion` and `quadratic` as defined above. At most 62. |
| `pairs[]` | Every pair of devices, `a` before `b` in request order: the `offset` of `a` less `b`, its `squared` length, the difference `quadratic` of `a` less `b` and its `quadratic_squared`. At most 1891. |

The array has at most 4096 units and 8192 cells inside the dummies. The same
request gives the same bytes on every platform: nothing but integer
arithmetic is used.

## What is not checked

- The plan's `rows`, `abutment` and group `orientation`. When present they are
  named in `unchecked`, and `satisfied` says nothing about them.
- The plan's `topology`, which concerns the inside of a block. A pattern is
  made from a pattern request, not from the plan's `common_centroid`
  topology.
- **The enclosure is flat.** Nested rings, a ring two rings claim, a ring that
  is itself mirrored or centred on a symmetry axis, and a symmetry axis that a
  ring's wall splits are errors, not unchecked intent. A ring is not rotated by
  the placer and has no variants. Wires use a ring's openings
  ([Guard rings in routing](#guard-rings-in-routing)) and compaction keeps the
  frame ([Guard rings in compaction](#guard-rings-in-compaction)), but `emit`
  refuses a ringed document rather than approximate it
  ([`docs/klt-contract.md`](klt-contract.md)).
- Design rules. `klt drc` and `klt lvs` remain the authority on drawn geometry.
- **A pin's shape is a square** of its layer's wire width about its position.
  The shape the device drew is not in the problem document.
- **The current is the whole net's**, applied to every segment. Nothing
  splits it between the branches of a tree, which over-sizes the branches
  and is safe. The limits come from the document: no process numbers are
  built in, no width step is assumed, and no electromigration limit is
  derived from the layer or the via.
- **Only the nets of `routing.pairs` are routed** unless
  `routing.route_unpaired` is set, and a pair only about one axis. Unpaired
  nets are routed one at a time with no rip-up or reordering. General signal
  and power routing, and extraction, belong to `klayout-tools` and `pex`.
