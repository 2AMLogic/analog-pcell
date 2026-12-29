# The `klt` contract

[`klayout-tools`](https://github.com/2AMLogic/klayout-tools) draws the devices
this planner arranges. `analog-pcell` reads what `klt gen` reports about each
block and writes a `klt gen-compose` request that places and wires them. This
document records, for one pinned build, which fields cross that boundary and
what the first end-to-end run returned.

Everything here comes from the `klayout-tools` command documentation at tag
`v0.10.10` and from running `klt` as an external program, as
[`CONTRIBUTING.md`](../CONTRIBUTING.md) requires. No `klayout-tools` or KLayout
source was opened, and nothing is copied from `klayout-tools`: the case under
[`fixtures/five-transistor-ota/`](../fixtures/five-transistor-ota/) is built
from this repository's own parameters and netlist. Every link in a Source
column is a page of that documentation at the tag.

## Pins

| What | Pinned to | Recorded in |
| --- | --- | --- |
| `klt` | `klayout-tools` 0.10.10, commit `a798840becfaaf58afc60767ee10e6721539611d`, a release build on KLayout 0.30.14 | `case.json` |
| PDK | `sky130A`, open_pdks `f6eeac7dad085ffcc829ccfd721f7b4ce39edcf7` | `case.json` |
| Rule deck | `sky130`, `sha256:293a797ec83ffe99843aefb706a2af006bb4a99ebb918687cc7f4ada0c7fa257` | `results/drc.json`, `results/lvs.json` |

Paths in the last column are relative to `fixtures/five-transistor-ota/`. The
build matters because a generator's geometry may change between `klt` releases
before 1.0 without any change to the request or to the JSON shape
([gen.md, Semantics and guarantees][gen-semantics]). The script refuses any
other build before it generates anything. The solver-placed cases pin the
same `klt` and the same open_pdks commit; the [`gf180mcu` case](#the-solver-placed-ota-on-gf180mcu)
names its own variant and decks.

Schema versions read in the run:

| Document | Schema | `schema_version` |
| --- | --- | --- |
| `klt gen` request | `klt.gen.request/1` | none |
| `klt gen` response | per command | 1 |
| `klt gen-compose` request | `klt.gen_compose.request/1` | none |
| `klt gen-compose` response | per command | 1 |
| `klt drc` request, response | `klt.drc.request/1` | none, 3 |
| `klt lvs` request, response | `klt.lvs.request/1` | none, 3 |

A response may gain fields without a bump. A renamed, removed or retyped field
comes with a bump, so the planner stops on a `schema_version` it does not know
and otherwise ignores fields it does not read
([gen.md, Semantics and guarantees][gen-semantics]).

## What is read from `klt gen`

The response has `schema_version` 1. Field meanings are from the cited
sections; the use is this planner's.

| Field | Use | Source |
| --- | --- | --- |
| `schema_version` | Stop unless it is 1. | [gen.md, Response][gen-response] |
| `generator` | Which generator drew the block. | [gen.md, Top-level fields][gen-fields] |
| `cell_name` | The cell `klt gen-compose` instantiates. | [gen.md, Top-level fields][gen-fields] |
| `dbu_um` | The grid of every coordinate below, and the unit the planner converts with. | [gen.md, Output database unit (dbu)][gen-dbu] |
| `bbox_um` | `{x0, y0, x1, y1}` in micrometres: the footprint for the overlap, spacing and symmetry checks. Corners may be negative. | [gen.md, Top-level fields][gen-fields] |
| `device_count` | Units drawn, dummies excluded. | [gen.md, `mos_array`][gen-mos] |
| `ports[].name` | The address a `connectivity[].pins[].port` or `pins[].port` uses. | [gen.md, `ports[]` entries][gen-ports] |
| `ports[].net` | `null` for every generator but `well_island`. | [gen.md, `ports[]` entries][gen-ports] |
| `ports[].layer` | `{layer, datatype, name}` of the pin. `name` is always `null`. | [gen.md, `ports[]` entries][gen-ports] |
| `ports[].x_um`, `ports[].y_um` | Pin position in the block's own frame. | [gen.md, `ports[]` entries][gen-ports] |
| `ports[].width_um`, `ports[].direction_deg` | Pin width and the way it faces: 0, 90, 180 or 270. | [gen.md, `ports[]` entries][gen-ports] |
| `ports[].strap_window_um` | Only on a `GAP_*` marker: where a strap may cross a ring opening. | [gen.md, `ports[]` entries][gen-ports] |
| `navigable_regions[]` | `{x0_um, y0_um, x1_um, y1_um}` boxes of metal-free space the generator reserved for a route. | [gen-compose.md, Request][compose-request] |
| `drc_hints.min_spacing_um` | The tightest spacing the generator used. Advisory. | [gen.md, `drc_hints` fields][gen-hints] |
| `drc_hints.foreign_clearance_um` | Clearance from unrelated geometry. Present only for `cap_array` and `res_array`. | [gen.md, `drc_hints` fields][gen-hints] |
| `drc_hints.matched_group_id` | Blocks that must stay matched share one. | [gen.md, `drc_hints` fields][gen-hints] |
| `drc_hints.snapped_to_grid` | Whether a requested dimension was rounded. | [gen.md, `drc_hints` fields][gen-hints] |
| `drc_hints.notes`, `warnings[]` | Generator remarks, carried into the report. | [gen.md, Top-level fields][gen-fields] |
| `provenance.klt_version`, `provenance.klt_git_commit`, `provenance.klayout_version` | Checked against the pins. | [json-contract.md, Shared `provenance` block][contract-provenance] |
| `pdk.variant`, `pdk.version` | Checked against the pins. | [gen.md, Response][gen-response] |

`klt gen` reports through the PDK's one resolver, so `pdk.variant` in a
response is the variant a block was drawn against
([gen.md, Request][gen-request]).

Not read: `gds_path`, which holds a host path; `provenance.pdk.source` and
`provenance.pdk.install`, which describe the host's PDK install; and
`subcell_naming_scheme`.

### What `klt gen` does not report

- **No keep-out.** The nearest fields are `drc_hints.min_spacing_um`, or
  `drc_hints.foreign_clearance_um` where present, a margin for the whole block,
  and `navigable_regions`, which lists space a route may use, not space it must
  avoid. Only `well_island` reports a box to stay clear of, as
  `drc_hints.well_keepout_box_um`
  ([gen.md, `drc_hints` fields][gen-hints]). Keep-outs and spacing rules
  therefore belong in the planner's own constraint document.
- **No occupied layers.** `ports[].layer` names pin layers only. No field lists
  the layers a block draws on, and `bbox_um` is the union over all of them.
- **Stability is limited to the pinned build.** Two runs of one build write the
  same bytes; across builds, compare geometry with `klt diff` or the geometry
  digest, not a byte hash
  ([json-contract.md, Stream-stability contract][contract-streams]). The digests
  in `results/` are meaningful only for the pinned build.

## What is written for `klt gen-compose`

The request names `klt.gen_compose.request/1`.

| Field | How the planner fills it | Source |
| --- | --- | --- |
| `schema` | `"klt.gen_compose.request/1"`. | [gen-compose.md, Request][compose-request] |
| `pdk.variant`, `pdk.root` | The variant every block was generated against. | [gen-compose.md, Request][compose-request] |
| `blocks[].id` | One name per placed block, used by every field below. | [gen-compose.md, Request][compose-request] |
| `blocks[].generator_report` | The block's `klt gen` response, inline, or a path relative to the request file. | [gen-compose.md, Request][compose-request] |
| `blocks[].orientation` | `none`, `mirror_x`, `mirror_y` or `rotate_180`. | [gen-compose.md, Block orientation][compose-orientation] |
| `blocks[].abuts` | Blocks placed against each other on purpose. | [gen-compose.md, Which hint the advisory reads][compose-hint] |
| `placement.strategy` | `"explicit"`: the origins are the solver's answer. | [gen-compose.md, Explicit placement][compose-explicit] |
| `placement.order` | Every block id, exactly once. | [gen-compose.md, Request][compose-request] |
| `placement.origins_um` | `{"x": …, "y": …}` per block: the translation added to the block's own `bbox_um` and ports. | [gen-compose.md, Request][compose-request] |
| `placement.target_bbox_um` | The other form: where each block's `bbox_um` `(x0, y0)` corner lands. Never both. | [gen-compose.md, Request][compose-request] |
| `connectivity[].net`, `.pins[].block`, `.pins[].port` | One entry per net with at least two pins. | [gen-compose.md, Request][compose-request] |
| `connectivity[].waypoints_um` | With a routes document, a net of one path: the corners and layer changes of the planner's route, its two pins included, as `[x, y]` or `[x, y, "layer_role"]`. Never written otherwise. | [gen-compose.md, Request][compose-request], [Changing plane mid-leg][compose-planes] |
| `connectivity[].legs[]` | With a routes document, a net of several paths: `{from_pin, to_pin, layer_role, width_um, waypoints_um}` per path, between two pins of the net. | [gen-compose.md, Request][compose-request], [Known limitations][compose-legs] |
| `connectivity[].layer_role`, `.width_um` | With a routes document, the plane and width of a net of one path, from the setup's `routing.layers` and the problem's layer width. | [gen-compose.md, Per-net routing planes][compose-planes] |
| `pins[]` | `{net, block, port}` for a net that is labelled where it is, not routed. | [gen-compose.md, Request][compose-request] |
| `routing.layer_role`, `routing.width_um` | The setup's `routing`. With a routes document, the plane and width of the first path, since `klt` requires one and every net then names its own. Both required once any `routing` key is set. Omit `routing` to validate pins without drawing metal. | [gen-compose.md, Request][compose-request] |
| `routing.cross_block_layer_role` | A second plane for a leg that would cross a block. | [gen-compose.md, Request][compose-request] |
| `options.cell_name`, `options.output` | The composed cell and its stream. | [gen-compose.md, Request][compose-request] |
| `options.check_placement` | `true` makes `klt gen-compose` refuse overlapping footprints and a block that outgrew its declared `bbox_um`. | [gen-compose.md, Opt-in placement gate][compose-gate] |

What the planner has to allow for:

- **Origins translate.** An explicit origin is added to the block's own frame.
  It does not move the block's `bbox_um` `(x0, y0)` corner onto the origin,
  because that corner need not be `0`
  ([gen-compose.md, `blocks[]` entries][compose-blocks]).
- **Orientation comes first.** `mirror_x` negates `x`, `mirror_y` negates `y`,
  `rotate_180` negates both, about the block's own `(0, 0)`, before the origin
  is added. A port's `direction_deg` flips with it
  ([gen-compose.md, Block orientation][compose-orientation]).
- **A ring cannot be composed.** `options.check_placement` judges the
  declared `bbox_um` of every block as a solid footprint and refuses any
  positive-area intersection, with no exception for a ring around the groups it
  encloses
  ([gen-compose.md, Opt-in placement gate][compose-gate]); its hollow-block
  routing concerns layer geometry and does not lift the gate. The request has
  no field with which to say that a ring encloses its members, so `emit`
  refuses a ringed placement ([`Enclosure`](#what-emit-refuses)) rather than
  disable the gate or send a request `klt` would reject.
- **No overlap check by default.** `explicit` placement composes overlapping
  origins without an error and only warns when two blocks are closer than a
  declared clearance. Two same-layer shapes that touch merge into one polygon,
  which no spacing rule reports, so `klt drc` cannot catch it
  ([gen-compose.md, Explicit placement][compose-explicit]). The planner's own
  checker is the gate for placement, and its request should set
  `options.check_placement`.
- **A declared `bbox_um` is trusted, not measured**
  ([gen-compose.md, A declared `bbox_um` is trusted, not verified][compose-trusted]).
- **A ringed block refuses routes.** A route to a port of a block with a guard
  ring is rejected unless the backbone goes through the ring's one opening or
  crosses above the ring on another plane
  ([gen-compose.md, Known limitations][compose-rings]).
- **The exit code is a shortcut.** `0` is every net routed, `1` an application
  error, `2` a usage error, `3` some net left unrouted. Gate on
  `unrouted_nets[]` ([gen-compose.md, Exit codes and errors][compose-exits]).

## The compose setup document (`analog-pcell.compose_setup/1`)

`analog-pcell emit` writes the request from four documents: the problem, the
layout plan it names, a placement and a compose setup. The first three are the
planner's own and hold none of what the request needs beyond the placement, so
the setup carries it. Unknown fields are errors, located by JSON path as for
the problem.

| Field | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | `"analog-pcell.compose_setup/1"` |
| `pdk.variant` | yes | The variant every response was generated against, as `klt pdk find --pdk` takes it. |
| `pdk.root` | no | An install root. Absent, `klt` resolves the variant. |
| `blocks[]` | yes | One entry per block of the problem, with at least one block. |
| `blocks[].id` | yes | A block of the problem. |
| `blocks[].generator_report` | for a rigid block | Path of the block's `klt gen` response, relative to the setup file. |
| `blocks[].variants[]` | for a variant-bearing block | `{variant_id, generator_report}`: one response per shape the block offers, so whichever the placement selects is at hand. |
| `routing` | no | `{layer_role, width_um}`: the plane and width of every net, which `klt` then draws itself. With a routes document, `{layers: [{layer, layer_role}]}` instead: the `klt` role of each routing layer of the problem, each layer once and no two layers on one role; every path then names its own plane and width. Absent, no metal is drawn: `klt` validates the nets and reports each one `unrouted`. |
| `pins[]` | no | `{net, block, port}`: a net of one pin, labelled where it is. Its net name must be unique across the labels and the problem's nets. |
| `options.cell_name`, `options.output` | yes | The composed cell and its stream. |

Each selected generator report names its stream in `gds_path`. A relative
`gds_path` is resolved from the directory containing that report. Save the
report beside the stream, or give the stream's absolute path when saving the
report elsewhere. `emit` writes an absolute stream path into the inline
report, so the request file and the `klt gen-compose` working directory can
be elsewhere. The stream must still be accessible there. `pdk.root` and
`options.output` are passed on to `klt` as supplied.

`emit` runs the checker on the placement first. A placement that breaks a
constraint is refused with the checker's report on standard output (exit
status 1, nothing written). One that passes gives the request, field by field:

| Request field | From |
| --- | --- |
| `schema` | `"klt.gen_compose.request/1"`. |
| `pdk` | The setup's `pdk`. |
| `blocks[]` | Every block of the problem, in the problem's order, with its response inline and the placement's `orientation`. The response is the one for the shape the placement selects. |
| `placement.strategy`, `.order` | `"explicit"`, and every block id in the problem's order. |
| `placement.origins_um` | Each block's `(x, y)` from the placement, in micrometres. Never `target_bbox_um`, which would move a block whose `bbox_um` does not start at `0`. |
| `connectivity[]` | The problem's `nets[]`, in document order, each pin naming the `port` of its name. The order is the order `klt` routes in, and every route is an obstacle for the next net. |
| `pins[]` | The setup's `pins[]`. |
| `routing` | The setup's `routing`. |
| `options.check_placement` | `true`: the checker has passed, so `klt` refuses an overlap rather than composing one. |
| `options.cell_name`, `options.output` | The setup's. |

Not written: `blocks[].abuts`, since the planner declares no abutment;
`routing.cross_block_layer_role`, since a path that must change plane says so
itself; and `waypoints_um`, `legs[]` and the per-net `layer_role` and
`width_um` without a routes document, when `klt` draws every net itself.

### Units in both directions

The problem and the generator can use different database units. `emit`
converts the problem's coordinates to micrometres (`dbu * dbu_nm / 1000`),
then compares footprints as integer counts on the report's `dbu_um` grid.
Every report bounding-box coordinate and every port coordinate must lie on
that grid, including ports used only for labels. Each emitted placement
origin must also be representable on its block's generator grid. Grid
conversion allows only floating-point roundoff near an integer count.

### What `emit` refuses

Each is a typed error, `EmitError`, naming the block, net or field, and the
command writes no request.

| Error | When |
| --- | --- |
| `Violations` | The checker finds a constraint broken. The report is carried. |
| `Unchecked` | The layout plan has `rows`, `abutment` or a `device_groups[].orientation`, which the checker does not verify and the request would drop. |
| `KeepOuts` | The problem has `keep_outs` and the setup has `routing`: the router of `klt gen-compose` never sees a keep-out, so a route could cross one. Without `routing` no metal is drawn, and the keep-outs hold as checked. |
| `RoutingPairs` | The problem's `routing.pairs` is not empty and no routes document is given: `klt gen-compose` routes each net on its own and mirrors nothing. |
| `RoutingConstraints` | The problem declares a two-layer `routing` model, the setup requests metal and no routes document is given. `klt gen-compose` cannot honor that model's layers, widths, spacings, via, grid, obstructions and pin layers. Omit setup `routing` to validate connectivity without drawing metal, or give the routes. |
| `Enclosure` | The layout plan has a ring (a group with a nonempty `encloses`), which the checker has passed. `klt.gen_compose.request/1` cannot say that a ring's footprint encloses its members, so `options.check_placement` would refuse the ring against each of them, and without the gate no check would: the request is not written, with or without routes. The ring ids are carried. |
| `RouteViolations` | The route checker finds a rule broken in the routes document. Its report is printed instead, as for `Violations`. |
| `UnroutedNets` | A net of the problem has no route in the routes document. `klt` would draw it on its own, without the planner's spacing, obstructions or other rules. |
| `Route` | One route cannot be drawn as paths between pins; `net` names it and `problem` says what is wrong, as under [The planner's routes](#the-planners-routes). |
| `DatabaseUnit` | A placement origin cannot be represented on its block's generator grid. |
| `Footprint` | A block's `bbox` in the problem differs from its response's `bbox_um`, or a pin has no port of its name at its position. The placement was then computed on geometry `klt` will not draw. |
| `Variant` | A response names another `pdk.variant` than the setup. |
| `UnknownPort` | A `pins[]` label names a port its block's response does not have. |
| `LabelOnNet` | A `pins[]` label lands on a port a routed net already connects, which `klt` rejects. |
| `Report` | A response is malformed, lacks a non-empty `generator`, `cell_name` or `gds_path`, has an invalid port name, or has a coordinate off its own grid. The path is inside the response. |
| `Input` | A document is malformed, there are no blocks to compose, or the setup disagrees with the problem. This includes a missing or duplicate block, a wrong response shape, an invalid option, a duplicate net name, an unknown label block or a port labelled twice; and, for the routes, a routes document that disagrees with the problem, a `routing.layers` that names a layer the problem does not have, leaves one out, or puts two layers on one role, and `routing.layers` without a routes document. |

## The planner's routes

`analog-pcell emit --routes <file>` adds a fifth document, an
`analog-pcell.routes/1`: the `outcome.routes` of `analog-pcell route`, or
routes drawn by hand for the same placement ([formats.md](formats.md), Routes
document). The planner's routes then reach the layout: `klt gen-compose`
draws each one as the path it is told, instead of routing the net its own
way.

`emit` runs the route checker on the document first, with the problem and
the placement, and refuses routes it finds defective with `RouteViolations`.
It then needs every net of the problem to have a route there
(`UnroutedNets` otherwise), since a net without one would be drawn by `klt`
alone; `analog-pcell route` routes the nets of `routing.pairs` only, unless
the problem sets `routing.route_unpaired`. Without it, a net in no pair needs
a hand-drawn route or the problem needs no such net.
With routes, `RoutingPairs` and `RoutingConstraints` no longer apply: the
routes carry the two-layer model. `KeepOuts` still does, with or without
routes, because `klt`'s own stubs and via ladders never see a keep-out.

The setup's `routing.layers` maps each routing layer of the problem to a `klt`
layer role. Each route becomes paths between the pins of its net:

- **A net of two pins** is one path, written as the net's `layer_role`,
  `width_um` and `waypoints_um`.
- **A net of more pins** is a tree, as the router draws it. It is cut into
  paths, each from a pin up to the nearest pin between it and the net's first
  pin, which roots the tree. Every path is a `legs[]` entry between those two
  pins. A path may run along a part of the tree another path already covers;
  `klt` merges overlapping legs of one net ([gen-compose.md, Hand-routing
  individual legs][compose-legs]).
- **Waypoints** are the two pins and, between them, every corner and every
  layer change of the path, in micrometres on the generator grid. A layer
  change is `[x, y, "layer_role"]`, the role of the layer the path continues
  on ([gen-compose.md, Changing plane mid-leg][compose-planes]). A layer
  change right at a pin is not written: the leg's `layer_role` is the layer
  of its first wire, and `klt` drops its own via from the pin to that plane.
  With the pins as the first and last waypoint, `klt` draws the path from pin
  centre to pin centre and nothing of its own between them; `waypoints_um`
  may not be empty, which is why a straight path writes the two pins alone.
- **Width** is the width of the path's wires on the problem's layer, the
  layer's own unless the segment states one, in micrometres. A path of wires
  of different widths is refused.

A route is refused with `Route { net, problem }` when the form cannot carry
it:

| `problem` | When |
| --- | --- |
| `OffPath` | A wire or layer change lies at a point no path between two pins passes through: a branch that ends away from every pin, a piece apart from the rest, or a layer change nothing uses. |
| `OffPin` | The route does not run through a pin of the net. The route checker is satisfied when a wire touches the pin's edge; a path cannot start anywhere but at the pin itself. |
| `Coincident` | Two pins of the net are at one point, so the path between them has no length. |
| `Loop` | The route joins two of its points twice. The router draws a tree, and paths between pins cannot cover a loop. |
| `ViaRow` | A layer change of several via squares, where `klt` draws one via ladder. |
| `Widths` | One path joins wires of different widths; `klt` draws one width per path. |
| `Grid` | A waypoint or a width, in problem database units, is not representable on the `dbu_um` grid of a block's report. |

What `emit` does not judge: whether the two nets of a pair mirror each other.
The routes document holds geometry only; `analog-pcell route` reports each
pair's `mirrored` and `asymmetry`, and `emit` carries the routes as drawn,
mirrored or not. A pair is `crosses_axis` when each of its nets is symmetric
about the axis on its own, as a net joining the two halves of a split device
is, and such a pair is routed apart on purpose.

What is handed on is the planner's centreline, not its geometry:

- **klt's stubs and ladders.** `klt` draws its own approach stub at each pin
  and its own via ladder at each layer change, the latter a cut with landing
  pads of `klt`'s sizing; neither the problem's `routing.via.size` nor its
  `routing.layers[].via_pad` is carried. Without `via_pad` the planner judges
  the via square, and `klt` may draw a larger pad. Stating the pad `klt`
  draws ([Landing pads](#landing-pads)) lets the planner leave room for it.
  `klt drc` on the composed stream stays the gate, as for any metal.
- **Widths are floored by the deck.** `klt` refuses a path width below the
  minimum of the plane it is drawn on, and of every plane it changes to, as
  an application error ([gen-compose.md, Request][compose-request]). `emit`
  writes the problem's widths; the script reports `klt`'s refusal.
- **klt's obstacles are its own.** A path is checked against every block's
  drawn geometry on its plane and against the routes drawn before it; a path
  `klt` finds crossing a block is reported `routed: false` and, for a named
  leg, the net may still be connected another way. So a caller reads
  `nets[].legs[].routed`, not `nets[].status` ([gen-compose.md, Hand-routing
  individual legs][compose-legs]). `scripts/klt-emit.py` refuses any leg not
  `routed`.

### Landing pads

`routing.layers[].via_pad` ([`formats.md`](formats.md#routing)) is how the
planner is told the size. The number is `klt`'s, not the planner's, and it
was obtained by measurement: composing the
[routed tail case](#the-routed-tail-case) with `klayout-tools` 0.10.10 on
`sky130A` and reading the composed stream with `klt inspect tail_placed.gds
--format json`. Every layer change has a 0.42 by 0.42 µm square on `li1`
(67/20) and on `met1` (68/20) about a 0.17 µm `mcon` cut (67/44), at the pins
and nowhere else in that case. So the case states `via_pad: 420` on both
layers, with `dbu_nm: 1`.

The size is not a constant of the process. It depends on the request (the
ringed-blocks note below records 0.29 µm and 0.32 µm pads with
`routing.minimal_ladder`), and it may change with the `klt` version, so it
has to be measured again for another request, plane pair or build.

## What is read back

| Report | Fields read | Source |
| --- | --- | --- |
| `klt gen-compose`, `schema_version` 1 | `bbox_um`; `blocks[].offset_um`, `.bbox_um`, `.orientation`, `.placed_cell_name`, `.source_digest`; `nets[].status`, `.routed`, `.route_length_um`, `.legs[].routed`, `.legs[].pins`, `.legs[].route_length_um`, `.legs[].reason`; `unrouted_nets[]`; `ports[]` and `pins[]`; `drc_hints.matched_groups[]`; `warnings[]` | [gen-compose.md, Response][compose-response], [`blocks[]` entries][compose-blocks], [`drc_hints` fields][compose-hints] |
| `klt drc`, `schema_version` 3 | `status`, `violation_count`, `rule_counts`, `violations[]`, `coverage` | [drc.md, Top-level fields][drc-fields] |
| `klt lvs`, `schema_version` 3 | `status`, `counts`, `error_count`, `category_counts`, `mismatches[]`, `body_verification`, `device_parameter_coverage`, `net_correspondence[]`, `pin_set_difference` | [lvs.md, Top-level fields][lvs-fields] |

`nets[].status` is `routed`, `partial` or `unrouted`, so a caller reads it and
not only `routed`, which is `false` for both of the last two
([gen-compose.md, Top-level fields][compose-fields]). `klt drc` exits `3` for
violations and `klt lvs` exits `3` for a mismatch
([drc.md, Exit codes][drc-exits], [lvs.md, Exit codes][lvs-exits]).

The planner also writes the two request documents. A `klt.drc.request/1` names
the stream, the rule deck and the top cell
([drc.md, Request document][drc-request]). A `klt.lvs.request/1` names the
stream with its extraction deck, and the reference netlist with its top
([lvs.md, Request][lvs-request]). The case's own are `drc-request.json` and
`lvs-request.json`. Each `mismatches[]` entry of an LVS report carries a
`severity`, a `category` and a `description`
([lvs.md, Response][lvs-response]); its warnings are the entries with severity
`warning`.

## Units

`klt` reports micrometres as floating-point numbers, such as
`0.21000000000000002`, with `dbu_um` per block: `0.001` on `sky130A` and on
`gf180mcuD`. The planner's own documents use integer database units (#2).
The conversion is `round(value_um / dbu_um)`. Every coordinate of the
committed footprints lands within 1e-12 of an integer, so nothing is rounded
in practice. A value that does not land on the grid is an error, not
something to round.

The planner's placement must apply `orientation` about the block's local
`(0, 0)` and then translate, the order `klt gen-compose` uses, and use the same
four orientation names. It then maps onto `klt gen-compose` field for field:
each block's translation, in micrometres, becomes `placement.origins_um[id]`.
The placement problem document of #2 is to take each block's `bbox` from
`bbox_um` and its `pins` from `ports[]`, in database units.

## The five-transistor OTA case

### Circuit

An NMOS input pair `M1`, `M2`, a PMOS mirror load `M3`, `M4` with `M3`
diode-connected, and an NMOS tail current source `M5`. `VINN`, at the gate of
`M2`, is the inverting input. Every device is drawn with `W` = 1.0 µm and
`L` = 0.15 µm. The reference netlist is
[`ota5.spice`](../fixtures/five-transistor-ota/ota5.spice).

### Blocks and placement

| Block | Generator | Parameters | `bbox_um` | Ports |
| --- | --- | --- | --- | --- |
| `tail` | `mos_array` | one unit, no dummies | (-0.125, -0.15) to (1.215, 1.57) | `U0_S`, `U0_D`, `U0_G` |
| `pair` | `diff_pair` | `splits: 1`, NFET, no ring | (-0.125, -0.15) to (1.215, 3.69) | `Q1_1_*`, `Q2_1_*` |
| `load` | `diff_pair` | `splits: 1`, PFET, mirror names, gate contacts, no ring | (-0.15, -0.15) to (1.24, 4.79) | `M1_1_*`, `M2_1_*` |

The requests are in [`blocks.json`](../fixtures/five-transistor-ota/blocks.json)
and [`compose-request.json`](../fixtures/five-transistor-ota/compose-request.json).
The blocks sit in a row at explicit origins `tail` (0, 0), `pair` (3, 0) and
`load` (8, 0) micrometres. `load` is mirrored with `mirror_x`, which puts its
drains on its west edge, across from the drains of `pair`. Four nets are routed
on `metal` at 0.17 µm: `TAIL` (three pins), `N1` (four pins: it is also the
mirror's gate node), `VOUT` and `VDD`. Four ports are labelled where they are:
`VINP`, `VINN`, `VBIAS` and `VSS`. The blocks carry no guard ring: a route into
a ringed block is refused on the ring's own plane, and the ringed variant
described below did not complete on a higher plane either.

### Results as recorded

Recorded by `scripts/klt-case.py update` with the pinned build. The files are
the reports as `klt` printed them, less the fields named under
[Regenerating](#regenerating).

| Stage | Result |
| --- | --- |
| `klt gen` | Three blocks, no `warnings`. Each carries one `drc_hints.notes` entry: for `tail`, that its gate length is below the generator's own 0.28 µm default and its source and drain pads were padded clear of the gate; for `pair` and `load`, that no guard ring was drawn. |
| `klt gen-compose` | Exit 0. 4 of 4 nets routed: `TAIL` 4.79 µm, `N1` 7.355 µm, `VOUT` 3.64 µm, `VDD` 2.86 µm. `unrouted_nets: []`, `warnings: []`. Cell bbox (-0.125, -0.15) to (8.15, 4.79) µm. |
| `klt drc` | Exit 0. `status: clean`, 0 violations. 73 rules checked, 81 inapplicable, none unchecked or unknown. |
| `klt lvs` | Exit 0. `status: match`. 10 of 10 nets, 5 of 5 devices and 9 of 9 pins matched. 0 errors, 3 warnings: two `device.body_unverified` entries and one `topology` entry for the unused `pnp` class. |

A second run of the pinned build regenerated output equal to every committed
file.

### What the case does not show

- **Body ties.** The blocks draw no substrate tap and no well tie, so LVS
  compared three NMOS bodies against the deck's synthesized substrate net and
  two PMOS bodies against an unnamed well net. That is the two
  `device.body_unverified` warnings, and `body_verification.status` is
  `unverified`. The reference netlist states the bodies as drawn, with the
  mirror's well as its own net. A schematic that ties the PMOS bodies to `VDD`
  does not match this layout.
- **Device size only.** LVS compared `L` and `W`. `AS`, `AD`, `PS` and `PD` are
  listed under `device_parameter_coverage` as not compared.
- **Pins are labels.** `VINP`, `VINN`, `VBIAS` and `VSS` are text at the port,
  not routes to an edge of the cell.
- **A partial rule set.** `klt drc` ran `klayout-tools`' curated `sky130`
  deck, which models a subset of the PDK's rules
  ([drc.md, Coverage][drc-coverage]). `coverage.rules_checked` and
  `coverage.inapplicable` say what ran on this layout.
- **One process for this case.** `sky130A` on `klt` 0.10.10 only. The
  solver-placed cases below also run on `gf180mcuD` and `ihp-sg13g2`.
- **Ringed blocks were not routed.** A variant with a guard ring on all three
  blocks, a `VSS` net from the tail's source to the rings' taps, and the routes
  on `metal2` routed `TAIL`, `N1` and `VSS`. `VOUT` and `VDD` did not: each
  via landing pad of 0.42 µm sat 0.475 µm, centre to centre, from the `N1`
  route's pad, where `klt gen-compose` needs 0.56 µm for a pad that size to
  clear a neighbouring terminal. With `routing.minimal_ladder` the pads shrank
  to 0.29 µm and 0.32 µm and were still rejected, at 0.41 µm and 0.425 µm from
  the `N1` route. A tied layout needs wider terminal pitches before it can be
  recorded. The committed case is the ringless one.

### Regenerating

```sh
scripts/klt-case.py check      # regenerate with the pinned build and compare
scripts/klt-case.py update     # regenerate and rewrite footprints.json and results/
scripts/klt-case.py selftest   # needs neither klt nor a PDK; run in CI
```

`check` needs `uvx`, which fetches `klayout-tools==0.10.10` into a throwaway
environment, and an installed `sky130A` that `klt pdk find` resolves. It exits
with 2 before generating anything when the `klt` it runs is not the pinned
release, commit and KLayout version, and also when a report names another PDK.
It exits with 1 when a stage passed but a regenerated footprint or recorded
result differs from the committed file, naming the block and field, and with 3
when a stage fails.

The committed files:

- `footprints.json`, `analog-pcell.footprints/1`: per block, `id` and `params`
  from the request, then `generator`, `cell_name`, `device_count`, `dbu_um`,
  `bbox_um`, `ports`, `navigable_regions`, `drc_hints` and `warnings` as the
  report gave them. The header carries the `klt` version, commit, KLayout
  version, the PDK variant and version, and the `schema_version` of the reports.
- `results/compose.json`, `results/drc.json`, `results/lvs.json`: the stage
  reports without their path and PDK echo fields, which are `gds_path` and `pdk`
  for `klt gen-compose`, `file` and `portable_paths` for `klt drc`, and `layout`
  and `reference` for `klt lvs`. `provenance` is kept to `klt_version`,
  `klt_git_commit`, `klt_reinstall_spec`, `klayout_version`, `deck` and
  `input`, and its `pdk` to `name`, `variant` and `version`. The DRC record
  also leaves out the deck's own rule lists `deck_layers`, `deck_scope`,
  `rules_skipped`, `unmodeled_notes` and `unmodeled_rules`. Nothing else is
  changed.

`selftest` changes each bounding-box and port coordinate of a copy of
`footprints.json` by one database unit and requires `compare` to reject it and
name the block. It changes one value of every other kind of field as well, and
it checks that the version guard refuses a development build, another release,
another commit and another KLayout version.

## The solver-placed five-transistor OTA case

The circuit above with every device its own block, so that `place` has a pair
of one size to mirror: `mos_array` draws `m1` to `m5` as one unit each, with
W = 1.0 µm and L = 0.15 µm. Nothing in the case is placed by hand. It is under
[`fixtures/placed-ota/`](../fixtures/placed-ota/).

### Blocks

| Block | Generator | Parameters | `bbox_um` | Ports |
| --- | --- | --- | --- | --- |
| `m1`, `m2`, `m5` | `mos_array` | one unit, no dummies, NFET, contacted gate | (-0.125, -0.15) to (1.215, 1.97) | `U0_S`, `U0_D`, `U0_G` |
| `m3`, `m4` | `mos_array` | one unit, no dummies, PFET, contacted gate | (-0.15, -0.15) to (1.24, 2.27) | `U0_S`, `U0_D`, `U0_G` |

The requests are in [`blocks.json`](../fixtures/placed-ota/blocks.json). The
gates are contacted because `m3`'s and `m4`'s are on the routed net `N1`:
without `gate_contact`, `U0_G` is bare poly and `klt gen-compose` refuses to
route to it. A contacted gate moves `U0_G` onto the local-interconnect layer
and grows the unit by 0.4 µm.

### Problem

[`problem.json`](../fixtures/placed-ota/problem.json) takes each `bbox` from
`bbox_um` and each `pins` from `ports[]`, in database units. `m1` and `m2`
mirror about the horizontal axis `diff`, with `m5` centred on it, so the
sources of the pair face the same way and `TAIL` joins them in a line. `m3`
and `m4` mirror about the vertical axis `load`. `min_spacing` is 0.5 µm, and
the PMOS pair has 1.3 µm between them: each carries its own well, and the
PDK's `nwell.2a` keeps distinct wells 1.27 µm apart, which `klt drc` reports
as `nwell.space.1` when they are closer. The nets are in the order `VOUT`,
`VDD`, `N1`, `TAIL`, which is the order `klt gen-compose` routes them in.
`VDD` and `VOUT` need the higher planes that `klt` climbs to when `metal` is
refused; routed after `N1`, their via landing pads land on its routes. The
axes and the nets belong to no process: all three solver-placed cases take
them from [`fixtures/placed-ota.shared.json`](../fixtures/placed-ota.shared.json),
which [the `gf180mcu` case](#the-solver-placed-ota-on-gf180mcu) describes.

### Results as recorded

Recorded by `scripts/klt-emit.py update` with the pinned build, from the
placement `place --seed 7 --moves 20000` finds (`moves_used` 2516, area
33 292 800 and wirelength 20 165 database units). The same placement is found
for every seed tried.

| Block | Origin (µm) | Orientation |
| --- | --- | --- |
| `m1` | (1.965, 0.15) | `none` |
| `m2` | (1.965, 5.09) | `mirror_y` |
| `m3` | (0.15, 5.89) | `none` |
| `m4` | (3.93, 5.89) | `mirror_x` |
| `m5` | (0.125, 1.71) | `none` |

| Stage | Result |
| --- | --- |
| `klt gen` | Five blocks, no `warnings`. |
| `klt gen-compose` | Exit 0, with `options.check_placement` on. 4 of 4 nets routed: `VOUT` 2.005 µm, `VDD` 3.36 µm, `N1` 19.145 µm, `TAIL` 6.28 µm. `unrouted_nets: []`, `warnings: []`. Cell bbox (0, 0) to (4.08, 8.16) µm. Every `blocks[].bbox_um` equals the placement's placed box, in database units. |
| `klt drc` | Exit 0. `status: clean`, 0 violations. 98 rules checked, 56 inapplicable, none unchecked or unknown. |
| `klt lvs` | Exit 0, `status: match`, 0 errors. All 5 devices, 11 nets and 9 pins matched. |

LVS compares the composed cell `ota5_placed` with the `ota5` subcircuit.
The request sets `options.anchor_top_level_pins` so each of the nine pins
must match by name. Exchanging the `M1` and `M2` gate nets in the reference
then produces two `device.unmatched` errors. See the
[LVS request](../fixtures/placed-ota/lvs-request.json) and
[recorded result](../fixtures/placed-ota/results/lvs.json).

### What the case does not show

- **The routes are `klt`'s, not the planner's.** `klt gen-compose` routes each
  leg as an exit stub, one corner and an entry stub, and climbs to a higher
  plane when that is refused. `N1` is 19 µm long because of it.
- **The placement is not chosen for routability.** The axes and the net order
  were found by trying. With a vertical axis for the input pair, or with `N1`
  routed first, `klt` leaves nets unrouted; the placer minimises area and
  wirelength and knows nothing of the router.
- **Body ties.** The reference gives `M3` and `M4` separate well nets,
  `WELL3` and `WELL4`, because each PMOS block draws its own untied n-well.
  The three NMOS bodies share the deck's synthesized substrate net `VSUBS`.
  LVS reports `body_verification.status: unverified` for all five devices.
  The layout has no well ties or substrate tap to verify a supply connection.
- **Pins and rule coverage.** The same pin-label and DRC deck limits apply as
  in the hand-placed case.

### Regenerating

```sh
cargo build -p analog-pcell
scripts/klt-emit.py check      # place, emit, run klt, and compare with the committed results
scripts/klt-emit.py update     # the same, rewriting results/
scripts/klt-emit.py selftest   # needs the binary, but neither klt nor a PDK; run in CI
```

The script saves each block's response under `gen/`, where
[`compose-setup.json`](../fixtures/placed-ota/compose-setup.json) names it,
with an absolute path to the generated stream. It records the composed
report's source paths relative to the work directory so the results can be
compared across runs. It exits with
2 before generating anything when the `klt` it runs is not the pinned build,
and with 2 when `place` finds no placement or `emit` refuses. It exits with 3
for an unrouted net, a misplaced block, a DRC violation or an LVS mismatch.
When every stage passes, `check` exits with 1 if any regenerated result
differs from its committed file. `selftest` places the problem again,
compares each block with the recorded placement and checks that the recorded
LVS match used pin anchoring.

## The solver-placed OTA on `gf180mcu`

The circuit and the constraints above on a second process, under
[`fixtures/placed-ota-gf180mcu/`](../fixtures/placed-ota-gf180mcu/). It runs
through the same `scripts/klt-emit.py` with `--case`, which reads the variant
from `case.json` and nowhere else: nothing in that script, in
`scripts/shared-constraints.py` or in the Rust code branches on a process
name.

### Pins

Paths are relative to `fixtures/placed-ota-gf180mcu/`.

| What | Pinned to | Recorded in |
| --- | --- | --- |
| `klt` | `klayout-tools` 0.10.10, commit `a798840becfaaf58afc60767ee10e6721539611d`, a release build on KLayout 0.30.14 | `case.json` |
| PDK | `gf180mcuD`, open_pdks `f6eeac7dad085ffcc829ccfd721f7b4ce39edcf7` | `case.json` |
| Rule deck | `gf180mcu`, `sha256:7c0dac6079468624089ff27ed55de0b45b9718653d7798c26fff1833df1f848c` | `results/drc.json`, `results/lvs.json` |

### What is shared, and what the process changes

[`fixtures/placed-ota.shared.json`](../fixtures/placed-ota.shared.json) holds
the `symmetry_axes` and the `nets` of the three solver-placed cases, in the
order `klt gen-compose` routes them, and names the cases that carry them. Each
case's `problem.json` still holds a copy, because `place` and `emit` read one
file. `scripts/shared-constraints.py` keeps every copy equal to the shared
document, field by field and in document order: `check` names each difference
by its JSON path, `update` rewrites a copy that differs, and `selftest`
changes a pair, an axis, a net and the net order in a copy of one case and
requires `check` to name each one. It needs neither the binary, `klt` nor a
PDK, and runs in CI. The document also names
[the routed OTA case](#the-routed-ota-case) and
[its `gf180mcu` counterpart](#the-routed-ota-case-on-gf180mcu), which carry the
same axes and nets; the `gf180mcu` one adds the same tap ties as this case.

This case also ties its bodies, through tap pads the other processes do not
draw here. The document's `tap_ties` lists what one case adds to the shared
nets: `m3`'s and `m4`'s four pads after the source pins of `VDD`, and a last
net `VSS` of `m5.U0_S` and the pads of `m1`, `m2` and `m5`. `check` requires
the case's `nets` to be the shared ones with exactly these additions, and the
other cases to be the shared ones alone.

What the process changes besides: the `bbox` and `pins` of every block,
`min_spacing`, `spacings`, the device sizes in `blocks.json`, the `pdk` of
`plan.json` and `compose-setup.json`, the routing width, the decks of the two
`klt` requests, and the device sizes of the reference netlist.

### Blocks

| Block | Generator | Parameters | `bbox_um` | Ports |
| --- | --- | --- | --- | --- |
| `m1`, `m2`, `m5` | `mos_array` | one unit, no dummies, NFET, contacted gate, W = 1.0 µm, L = 0.6 µm | (-1.02, -1.23) to (2.62, 3.65) | `U0_S`, `U0_D`, `U0_G`, `TAP_PAD0` to `TAP_PAD3` |
| `m3`, `m4` | `mos_array` | one unit, no dummies, PFET, contacted gate, W = 1.0 µm, L = 0.6 µm | (-1.22, -1.23) to (2.82, 3.65) | the same |

The requests are in [`blocks.json`](../fixtures/placed-ota-gf180mcu/blocks.json).
The gate is 0.6 µm, the 5 V NMOS minimum of the PDK's rule deck (`PL.2_MV`)
and twice the 3.3 V minimum (`PL.2_LV`, 0.28 µm). Drawn without the
`Dualgate` marker, the devices are 3.3 V ones. `TAP_PAD0` to `TAP_PAD3` are
the substrate or well tap pads `mos_array` draws on `gf180mcu` at the
corners of the footprint, `net: null`; `sky130A` draws none. The problem
names all four pads of each block beside the three device pins, so that they
are routed: on `VDD` for the PMOS blocks, on `VSS` for the NMOS ones.

### Problem

[`problem.json`](../fixtures/placed-ota-gf180mcu/problem.json) takes each
`bbox` from `bbox_um` and each `pins` from `ports[]`, in database units. The
axes are the shared ones, and the nets are the shared ones with the tap ties.
`min_spacing` is 0.7 µm and the PMOS pair has 1.4 µm between them. Both were
chosen by trying, and neither is a spacing the deck requires:

- Both n-wells are tied to `VDD`, so the deck's equipotential rule,
  `nwell.space.1` at 0.6 µm, is the one that applies between them. 1.4 µm is
  the PDK's spacing between wells at different potentials (`NW.2b_LV`), more
  than these wells need. It is kept, with `min_spacing`, so that the placement
  is the one the case had before its bodies were tied.
- With the other spacings unchanged, every tenth of a micrometre from 0.5 µm
  to 1.0 µm as `min_spacing` routes every net with clean DRC and matching
  LVS. From 0.1 µm to 0.4 µm `klt gen-compose` leaves `TAIL`, `VSS` or both
  partial. At 0.3 µm and 0.4 µm `klt lvs` still reports `match` with `VSS`
  partial, since the substrate joins the NMOS taps by itself, so the script
  also fails a case on any net `klt` does not report as routed.

### Results as recorded

Recorded by `scripts/klt-emit.py update --case fixtures/placed-ota-gf180mcu`
with the pinned build, from the placement `place --seed 7 --moves 20000` finds
(`moves_used` 2516, area 158 695 200 and wirelength 64 040 database units).
The same placement is found for every seed tried. It is the arrangement the
`sky130` case gives: the input pair about `diff` with the tail inside it, and
the mirror pair above it about `load`.

| Block | Origin (µm) | Orientation |
| --- | --- | --- |
| `m1` | (5.36, 1.23) | `none` |
| `m2` | (5.36, 9.93) | `mirror_y` |
| `m3` | (1.22, 13.09) | `none` |
| `m4` | (8.26, 13.09) | `mirror_x` |
| `m5` | (1.02, 4.37) | `none` |

| Stage | Result |
| --- | --- |
| `klt gen` | Five blocks, no `warnings` and no `drc_hints.notes`. |
| `klt gen-compose` | Exit 0, with `options.check_placement` on. 5 of 5 nets routed on `metal` at 0.23 µm: `VOUT` 4.28 µm, `VDD` 29.00 µm, `N1` 25.46 µm, `TAIL` 14.56 µm, `VSS` 41.10 µm. `unrouted_nets: []`, `warnings: []`. Cell bbox (0, 0) to (9.48, 16.74) µm. Every `blocks[].bbox_um` equals the placement's placed box, in database units. |
| `klt drc` | Exit 0. `status: clean`, 0 violations. 67 of the deck's 128 rules ran on this layout, 61 were inapplicable, none unchecked or unknown. |
| `klt lvs` | Exit 0, `status: match`, 0 errors. All 5 devices, 8 nets and 8 pins matched, and `body_verification.status` is `verified`. 2 warnings: one `topology` for the unused `bjt` class and one `topology.top_level_pins_anchored`. |

LVS compares the composed cell `ota5_placed` with the `ota5` subcircuit of
[the reference](../fixtures/placed-ota-gf180mcu/ota5.spice), with
`options.anchor_top_level_pins` set so each of the eight pins must match by
name. The reference ties the bodies as a real amplifier does: the three NMOS
bodies on `VSS` and both PMOS bodies on `VDD`. Exchanging the `M1` and `M2`
gate nets in a copy of the reference produces two `device.unmatched` errors
and exit 3, as on `sky130`.

### A body on the wrong net

`case.json` lists wrong references under `lvs_mismatches`. For each one,
`check` and `update` move the body of that one device in a copy of the
reference, run `klt lvs` on it, and fail unless the status is `mismatch`:

| Change to the reference | `klt lvs` |
| --- | --- |
| `M3` body from `VDD` to `VSS` | `mismatch`, 4 errors: one `device.unmatched`, three `hints.rejected` |
| `M1` body from `VSS` to `VDD` | `mismatch`, 5 errors: one `device.unmatched`, four `hints.rejected` |

The answers are recorded in
[`results/lvs-mismatches.json`](../fixtures/placed-ota-gf180mcu/results/lvs-mismatches.json),
and this reproduces them:

```sh
scripts/klt-emit.py check --case fixtures/placed-ota-gf180mcu
```

`--work-dir <dir>` keeps each wrong reference and its request, as
`lvs-<name>.spice` and `lvs-<name>-request.json`.

### What the case does not show

- **LVS alone does not show that the NMOS taps are wired.** The substrate
  joins them whether or not `VSS` reaches them, as the partly routed spacings
  above show. That they are wired rests on `klt gen-compose` reporting `VSS`
  as routed. `body_verification.status: verified` is a statement about the
  compared body nets, not about tap distance or latch-up.
- **Device size only.** LVS compared `L` and `W`. `AS`, `AD`, `PS` and `PD`
  are secondary and listed under `device_parameter_coverage` as not compared.
- **Pins are labels.** `VINP`, `VINN` and `VBIAS` are text at the port, not
  routes to an edge of the cell.
- **The routes are `klt`'s, not the planner's.** Each leg is an exit stub,
  one corner and an entry stub, and climbs to a higher plane when refused.
  Here they reach `Metal5`. The placement is not chosen for routability, as on
  `sky130`: at a tighter `min_spacing` the router leaves a net unrouted.
- **A partial rule set.** `klt drc` ran `klayout-tools`' curated `gf180mcu`
  deck, 128 rules that are a subset of the PDK's own `gf180mcu.drc`
  ([drc.md, Coverage][drc-coverage]). For this layout:
  - `coverage.layers_checked` names the 15 layers the rules ran on: the
    blocks' `Nwell`, `Comp`, `Poly2`, `Pplus`, `Nplus` and `Contact`, and
    `Metal1` to `Metal5` with `Via1` to `Via4`, which is as far as the routes
    got. The three label layers in the stream, `34/10`, `36/10` and
    `81/10`, have no rule in the deck.
  - `coverage.unmodeled_rules`, which the record strips, lists 210 PDK rule
    ids the deck knowingly leaves out. For the layers this layout draws on
    they are the wide-metal spacings `M1.2b` to `M5.2b`, the contact and via
    end-of-line rules `CO.6a`, `CO.6b` and `V1.3c` to `V4.4c`, and every
    rule for the 5 V devices and their `Dualgate` marker (`_MV` and
    `DV.*`).
  - The list is not complete. The PDK's 3.3 V transistor rules have no
    counterpart in the deck and are not listed either; among them are the
    gate length `PL.2_LV` (0.28 µm), the poly endcap `PL.4_LV`, the field
    poly to `Comp` spacings `PL.5a_LV` and `PL.5b_LV`, the `Comp` overhang
    past the gate `DF.6_LV`, the contact to gate spacing `CO.7` and the
    different-potential well spacing `NW.2b_LV`. The `klt gen` documentation
    says the generator's `gf180mcu` geometry was margined against `DF.6_LV`,
    `PL.4_LV`, `PL.5a_LV`, `PL.5b_LV` and `CO.7` from the rule text alone,
    without a signoff deck to confirm it
    ([gen.md, PDK-family support][gen-families]). So `clean` is a statement
    about 67 rules, not signoff. A single `mos_array` block with a 0.2 µm
    gate, below `PL.2_LV`, passes `klt drc --deck gf180mcu` clean; at 0.1 µm
    the deck reports `poly2.width.1`.
  - The deck approximates the two tap-distance rules it does model: it
    selects whole `Comp` polygons, and its 3.3 V and 5 V selections rest on
    markers that are not complements. `coverage.approximated_rules` says so.
- **One build.** `klt` 0.10.10 only, as for `sky130A`.

### Regenerating

```sh
cargo build -p analog-pcell
scripts/klt-emit.py check --case fixtures/placed-ota-gf180mcu
scripts/klt-emit.py update --case fixtures/placed-ota-gf180mcu
scripts/klt-emit.py selftest --case fixtures/placed-ota-gf180mcu
scripts/shared-constraints.py selftest
```

The exit codes are those of the `sky130` case. `scripts/shared-constraints.py
check` compares every case with the shared document, and `update` rewrites a
case whose axes or nets differ from it.

## The solver-placed OTA on `sg13g2`

The circuit and the constraints above on a third process, under
[`fixtures/placed-ota-sg13g2/`](../fixtures/placed-ota-sg13g2/). It runs
through the same `scripts/klt-emit.py` with `--case`, and its directory
differs from the `gf180mcu` one only in what the process changes. The other
two cases' spacings do not carry over: with the `sky130` ones `klt
gen-compose` leaves `N1` unrouted and `klt drc` reports four `metal1.space.1`,
with the `gf180mcu` `min_spacing` it leaves `N1` unrouted too, and the
`gf180mcu` PMOS pair spacing is below this PDK's `NW.b1`.

### Pins

Paths are relative to `fixtures/placed-ota-sg13g2/`.

| What | Pinned to | Recorded in |
| --- | --- | --- |
| `klt` | `klayout-tools` 0.10.10, commit `a798840becfaaf58afc60767ee10e6721539611d`, a release build on KLayout 0.30.14 | `case.json` |
| PDK | `ihp-sg13g2`, IHP-Open-PDK `e73adb4045731ddec21634146d536380057f6a26` | `case.json` |
| Rule deck | `sg13g2`, `sha256:789879d45726d1c53e23e10c81beadab09be23121de330965428cb7df882d592` | `results/drc.json`, `results/lvs.json` |

The PDK version string is IHP-Open-PDK's own. This family is not an
`open_pdks` build, so the commit the other two cases pin has no counterpart
here.

### Blocks

| Block | Generator | Parameters | `bbox_um` | Ports |
| --- | --- | --- | --- | --- |
| `m1`, `m2`, `m5` | `mos_array` | one unit, no dummies, NFET, contacted gate, W = 1.0 µm, L = 0.13 µm | (0, 0) to (1.09, 1.92) | `U0_S`, `U0_D`, `U0_G` |
| `m3`, `m4` | `mos_array` | one unit, no dummies, PFET, contacted gate, W = 1.0 µm, L = 0.13 µm | (-0.31, -0.31) to (1.40, 2.23) | the same |

The requests are in [`blocks.json`](../fixtures/placed-ota-sg13g2/blocks.json).
The gate is 0.13 µm, the deck's `gatpoly.width.1` and this family's minimum.
`klt gen` notes that this is below the generator's own 0.28 µm default and
that it does not check the PDK's poly minimum width; the deck then did, and
passed it. No block draws tap pads on this family, so each has three ports,
all on `Metal1` because the gate is contacted. A PFET block is 0.31 µm larger
on every side than an NFET one because it draws its own `NWell` flush with its
box, and a `pSD` implant. An NFET block draws `Activ`, `GatPoly`, `Cont` and
`Metal1` only: `klt gen` notes that the family declares no S/D implant role
for `nfet`, so no `nSD` mask is drawn. The output database unit is 1 nm, as
on the other two cases.

### Problem

[`problem.json`](../fixtures/placed-ota-sg13g2/problem.json) takes each
`bbox` from `bbox_um` and each `pins` from `ports[]`, in database units. The
axes and the nets are the shared ones. `min_spacing` is 1.1 µm and the PMOS
pair has 1.9 µm between them. Both were chosen by trying:

- 1.9 µm keeps the two PMOS wells 1.9 µm apart or more. Each PMOS block
  draws its own n-well and nothing ties the two to one net, so the PDK's
  `NW.b1` applies, 1.80 µm of P-well between n-wells on different nets. The
  deck names `NW.b1` as unchecked because it has no net-aware spacing check
  for this family; only the geometric `nwell.space.1`, 0.62 µm, ran, which
  this placement cannot break. At 1.5 µm and 1.8 µm `klt gen-compose` leaves
  `VOUT` and `N1` unrouted; at 2.2 µm and 2.5 µm it leaves `N1` unrouted.
- 1.1 µm is the smallest tenth of a micrometre that routes every net, found
  with the PMOS pair at 2.0 µm and the routing width at 0.2 µm. At 0.5 µm,
  the `sky130` value, `klt gen-compose` leaves `N1` unrouted and `klt drc`
  reports four `metal1.space.1`; from 0.6 µm to 1.0 µm it still leaves `N1`
  unrouted, with DRC clean. From 1.3 µm to 1.6 µm it leaves `VOUT` and `N1`
  unrouted, and from 1.7 µm every net routes again. The router is not
  monotone in the spacing.

The routing width is 0.2 µm, the minimum width of `Metal2`, `Metal3` and
`Metal4` (`metal2.width.1`, `metal3.width.1` and `metal4.width.1`), which is
as far as the routes climb; `Metal1`'s is 0.16 µm. Every width tried, from
0.17 µm to 0.3 µm, routes every net.

### Results as recorded

Recorded by `scripts/klt-emit.py update --case fixtures/placed-ota-sg13g2`
with the pinned build, from the placement `place --seed 7 --moves 20000` finds
(`moves_used` 2517, area 51 497 600 and wirelength 26 580 database units).
The same placement is found for seeds 1 to 12. It is the arrangement the
other two cases give: the input pair about `diff` with the tail inside it,
and the mirror pair above it about `load`.

| Block | Origin (µm) | Orientation |
| --- | --- | --- |
| `m1` | (2.19, 0) | `none` |
| `m2` | (2.19, 6.04) | `mirror_y` |
| `m3` | (0.31, 7.45) | `none` |
| `m4` | (5.01, 7.45) | `mirror_x` |
| `m5` | (0, 2.06) | `none` |

| Stage | Result |
| --- | --- |
| `klt gen` | Five blocks, no `warnings`. `drc_hints.notes` names the 0.13 µm gate on every block and, on the NFET blocks, the missing `nSD`. |
| `klt gen-compose` | Exit 0, with `options.check_placement` on. 4 of 4 nets routed on `metal` at 0.2 µm: `VOUT` 3.47 µm, `VDD` 4.28 µm, `N1` 24.435 µm, `TAIL` 8.08 µm. `unrouted_nets: []`, `warnings: []`. Cell bbox (0, 0) to (5.32, 9.68) µm. Every `blocks[].bbox_um` equals the placement's placed box, in database units. |
| `klt drc` | Exit 0. `status: clean`, 0 violations. 42 of the deck's 68 rules ran on this layout, 26 were inapplicable and 7 rules of the PDK are listed as unchecked. |
| `klt lvs` | Exit 0, `status: match`, 0 errors. All 5 devices, 11 nets and 9 pins matched. 3 warnings: two `device.body_unverified` and one `topology.top_level_pins_anchored`. |

LVS compares the composed cell `ota5_placed` with the `ota5` subcircuit of
[the reference](../fixtures/placed-ota-sg13g2/ota5.spice), with
`options.anchor_top_level_pins` set so each of the nine pins must match by
name. The reference states the bodies as drawn: the three NMOS bodies on the
deck's substrate net `VSUBS`, and each PMOS on its own well net, `WELL3` or
`WELL4`. Exchanging the `M1` and `M2` gate nets in a copy of
the reference produces two `device.unmatched` errors and exit 3.

### What the case does not show

- **The bodies are tied to nothing.** No block draws a tap on this family, so
  the deck's six `nwell.*.nactiv.*` rules, which need an N+ well tie, were
  inapplicable. LVS compared the three NMOS bodies against the deck's
  synthesized substrate net `vsubs` and the two PMOS bodies against anonymous
  well nets, and `body_verification.status` is `unverified`. A schematic that
  ties the PMOS bodies to `VDD` does not match this layout.
- **The NFET blocks have no implant.** `mos_array` draws no `nSD` for `nfet`
  on this family, and the deck carries no `nSD` rule, so nothing checks what
  is not drawn. The deck recognises an NMOS device from `Activ` outside
  `NWell` and `pSD`, which is why the three still matched.
- **Device size only.** LVS compared `L` and `W`. `AS`, `AD`, `PS` and `PD`
  are secondary and listed under `device_parameter_coverage` as not compared.
- **Pins are labels.** `VINP`, `VINN`, `VBIAS` and `VSS` are text at the
  port, not routes to an edge of the cell.
- **The routes are `klt`'s, not the planner's.** Each leg is an exit stub,
  one corner and an entry stub, and climbs to a higher plane when refused.
  Here they reach `Metal4`, and `N1` is 24 µm long. The placement is not
  chosen for routability, as on the other two processes: at a tighter
  `min_spacing` the router leaves a net unrouted.
- **A partial rule set.** `klt drc` ran `klayout-tools`' curated `sg13g2`
  deck, 68 rules transcribed from the PDK's own `sg13g2_maximal.drc`
  ([drc.md, Coverage][drc-coverage]). For this layout:
  - `coverage.layers_checked` names the 12 layers the rules ran on: the
    blocks' `Activ`, `GatPoly`, `Cont`, `pSD` and `NWell`, and `Metal1` to
    `Metal4` with `Via1` to `Via3`, which is as far as the routes got. The
    three text layers in the stream, `8/25`, `10/25` and `30/25`, have no
    rule in the deck.
  - 26 rules were inapplicable for want of geometry: `Via4` and `Metal5` and
    above, the two MiM enclosure rules, and the six well-tie rules above.
  - `coverage.unchecked_rules` names 7 rules of the PDK that the deck knows
    and does not implement: `Cnt.g1`, `Cnt.g2`, `pSD.c`, `pSD.c1`, `pSD.d`,
    `pSD.d1` and `NW.b1`. It gives its reason for `NW.b1` only.
  - `coverage.unmodeled_rules`, which the record strips, lists 230 PDK rule
    ids the deck knowingly leaves out; `klt deck rules --deck sg13g2` lists
    the same 230 ([deck.md, `klt deck rules`][deck-rules]). For the layers
    this layout draws on they are `Gat.a3` and `Gat.a4`; `M1.c1`, `M1.d`,
    `M1.e` and `M1.f`, and `c`, `c1`, `d`, `e` and `f` of `M2` to `M4`;
    `b1` and `c1` of `V1` to `V3`; and `NW.b1`. The rest are the fill,
    antenna, seal-ring, slot, thick-gate, top-metal, pad, passivation and
    `LU` rules. So `clean` is a statement about 42 rules, not signoff.
- **One build.** `klt` 0.10.10 only, as for the other two cases.

### Regenerating

```sh
cargo build -p analog-pcell
scripts/klt-emit.py check --case fixtures/placed-ota-sg13g2
scripts/klt-emit.py update --case fixtures/placed-ota-sg13g2
scripts/klt-emit.py selftest --case fixtures/placed-ota-sg13g2
scripts/shared-constraints.py selftest
```

The exit codes are those of the `sky130` case. `klt` resolves the PDK
through `PDK_ROOT`, so point it at an install of IHP-Open-PDK at the pinned
commit; `uvx ciel enable --pdk-root <dir> --pdk-family ihp-sg13g2
e73adb4045731ddec21634146d536380057f6a26` fetches one without touching the
host's own install. `selftest` needs the binary, but neither `klt` nor a PDK,
and runs in CI for this case.

## The three processes compared

Every solver-placed case above is the same circuit, with the same axes and
the same nets in the same order, placed by `place --seed 7 --moves 20000` and
routed by a `klt gen-compose` request of the same shape. The database unit is
1 nm in all three. The numbers are from the committed `results/`; the planes
are from `klt inspect` on the regenerated streams, which `check` confirms
equal the committed reports.

| | `sky130A` | `gf180mcuD` | `ihp-sg13g2` |
| --- | --- | --- | --- |
| Device, W × L (µm) | 1.0 × 0.15 | 1.0 × 0.6 | 1.0 × 0.13 |
| NFET box, PFET box (µm) | 1.34 × 2.12, 1.39 × 2.42 | 3.64 × 4.88, 4.04 × 4.88 | 1.09 × 1.92, 1.71 × 2.54 |
| `min_spacing`, PMOS pair (µm) | 0.5, 1.3 | 0.7, 1.4 | 1.1, 1.9 |
| Routing width (µm) | 0.17 | 0.23 | 0.2 |
| `moves_used` | 2516 | 2516 | 2517 |
| Area (µm²) | 33.29 | 158.70 | 51.50 |
| Wirelength (µm) | 20.165 | 64.040 | 26.580 |
| Cell bbox (µm) | 4.08 × 8.16 | 9.48 × 16.74 | 5.32 × 9.68 |
| `VOUT`, `VDD`, `N1`, `TAIL` (µm) | 2.005, 3.36, 19.145, 6.28 | 4.28, 29.00, 25.46, 14.56 | 3.47, 4.28, 24.435, 8.08 |
| `VSS`, routed to the tap pads (µm) | label only | 41.10 | label only |
| Highest plane a route reaches | `met5` | `Metal5` | `Metal4` |
| `gen-compose`, `drc`, `lvs` | 4 of 4, clean, match | 5 of 5, clean, match | 4 of 4, clean, match |
| Deck rules, checked, inapplicable | 154, 98, 56 | 128, 67, 61 | 68, 42, 26 |
| PDK rules the deck lists as unchecked | 0 | 0 | 7 |
| Unmodeled PDK rule ids | 348 | 210 | 230 |
| LVS devices, nets, pins; warnings | 5, 11, 9; 4 | 5, 8, 8; 2 | 5, 11, 9; 3 |
| `body_verification.status` | `unverified` | `verified` | `unverified` |

What `clean` does not cover, per deck:

- `sky130`: the record lists no unchecked rule and no approximation. The
  three text layers in the stream, `67/5`, `68/5` and `69/5`, have no rule in
  the deck, and 56 of the 154 rules were inapplicable.
- `gf180mcu`: 210 unmodeled rule ids, the 3.3 V transistor rules that are in
  neither list, and four tap-distance rules that the deck approximates, as
  [its section](#the-solver-placed-ota-on-gf180mcu) says.
- `sg13g2`: 7 unchecked rules, among them the net-aware `NW.b1` that the
  PMOS pair spacing is chosen for; no `nSD` rule at all; and 230 unmodeled
  rule ids.

The areas are not comparable as a figure of merit: each is the smallest the
placer found for that process's footprints and its spacings, which route
every net and were chosen by trying. The route lengths are `klt`'s
and follow the spacing: on `sg13g2`, `N1` grows from 24 µm to 30 µm as
`min_spacing` goes from 1.1 µm to 2.0 µm.

## The routed input pair case

The planner's own routes reaching `klt`, under
[`fixtures/routed-pair/`](../fixtures/routed-pair/): `scripts/klt-emit.py`
runs `place`, `route`, `emit --routes`, `klt gen-compose`, `klt drc` and
pin-anchored `klt lvs`, and judges what `klt` drew against what the planner
asked for. It runs through the same script as the cases above with `--case`.

### Circuit

An NMOS input pair `M1`, `M2` whose tail is split into two units, `M5` and
`M6`, one on each side of the axis, each drawn as its own block so that the
two halves mirror each other. `TAILP` joins the drain-side terminal of `M1`
to `M5`, `TAILN` those of `M2` and `M6`; the two tail gates are `VBIAS` and
their other terminals `VSS`. `VINP` and `VINN` are the gates of `M1` and
`M2`, `OUTP` and `OUTN` their other terminals, labelled where they are. Every
device is drawn with `W` = 0.49 µm and `L` = 0.15 µm. The reference netlist
is [`pair.spice`](../fixtures/routed-pair/pair.spice).

### Blocks

| Block | Generator | Parameters | `bbox_um` | Ports |
| --- | --- | --- | --- | --- |
| `t1`, `m1`, `m2`, `t2` | `mos_array` | one unit, no dummies, NFET, contacted gate | (-0.125, -0.15) to (1.215, 1.46) | `U0_S`, `U0_D`, `U0_G` |

The requests are in [`blocks.json`](../fixtures/routed-pair/blocks.json).
`W` is 0.49 µm so that the three ports of a unit share one 0.335 µm lattice
in both directions: `U0_S` at (0.21, 0.245), `U0_D` at (0.88, 0.245) and
`U0_G` at (0.545, 1.25). The case uses the router's uniform lattice, which
needs every pin of every net on a node of one grid, and `place` does not know
of the grid, so the lattice is the one thing the case could not leave to the
solver. At `W` = 1.0 µm the gate port stands 1.26 µm above the source and
drain ports, three such pitches and 0.255 µm, and no pitch that separates
source from drain reaches it; `routing.grid.pin_tracks`
([`formats.md`](formats.md#routing)) routes such ports, but this case does not
use it and has not been run through `klt` with it.

### Problem

[`problem.json`](../fixtures/routed-pair/problem.json) takes each `bbox` from
`bbox_um` and each `pins` from `ports[]`, in database units, every pin on the
problem's `li1` layer. `t1` and `t2` mirror about the vertical axis `diff`,
and `m1` and `m2` do too, so the placer has two pairs of one size and no
self-symmetric block. `min_spacing` is 0.67 µm, which the lattice accepts:
the pair gaps the compacted packing leaves are even multiples of the pitch.

The routing model names two layers, `li1` and `met1`, each 0.17 µm wide, and
a 0.17 µm via. Every block obstructs `li1` and nothing else, which is what
`mos_array` draws on: the router reaches a pin as a point and leaves it
through a via, so every route runs on `met1` with a layer change at each of
its pins. That is the form `klt` draws when a leg names the `metal2` plane,
the sky130 role of `met1`, between two ports on `metal`, its role of `li1`:
`klt` drops its own via at each pin and runs the backbone on `met1`, where
the blocks draw nothing. The grid has pitch 0.335 µm, the least the widths
and spacings allow, and the outline is the routing region around the row.

The pairs are `VBIAS` with `VSS` and `TAILP` with `TAILN`, in that order. The
first pair is declared so that the router routes both nets at all, since
without `routing.route_unpaired` it routes the nets of `routing.pairs` only: each of the two is symmetric about
the axis on its own, joining the two tail units across it, so each has a pin
on either side and the router reports the pair `mirrored: false` with
`asymmetry: "crosses_axis"` and routes them apart. The second pair is the
mirrored one. The nets are in the order `TAILP`, `TAILN`, `VBIAS`, `VSS`,
which is the order `klt gen-compose` routes them in; none crosses another.

### Results as recorded

Recorded by `scripts/klt-emit.py update --case fixtures/routed-pair` with the
pinned build, from the placement `place --seed 7 --moves 20000` finds
(`moves_used` 2500, area 11 865 700 and wirelength 6030 database units). The
same placement is found for every seed tried.

| Block | Origin (µm) | Orientation |
| --- | --- | --- |
| `m1` | (-1.875, -1.85) | `none` |
| `t1` | (0.135, -1.85) | `none` |
| `t2` | (3.235, -1.85) | `mirror_x` |
| `m2` | (5.245, -1.85) | `mirror_x` |

The axis `diff` is at x = 1.685 µm. `analog-pcell route` gives every net a
straight `met1` wire with a layer change at each pin:

| Net | From | To | Length | Pair |
| --- | --- | --- | --- | --- |
| `TAILP` | `m1.U0_D` | `t1.U0_S` | 1.34 µm | `TAILP` mirrors `TAILN`: `mirrored: true` |
| `TAILN` | `m2.U0_D` | `t2.U0_S` | 1.34 µm | |
| `VBIAS` | `t1.U0_G` | `t2.U0_G` | 2.01 µm | `VBIAS` with `VSS`: `mirrored: false`, `crosses_axis` |
| `VSS` | `t1.U0_D` | `t2.U0_D` | 1.34 µm | |

| Stage | Result |
| --- | --- |
| `klt gen` | Four blocks, no `warnings`. |
| `emit --routes` | Four nets of two pins each, so four paths on `metal2` at 0.17 µm, each `waypoints_um` its two pins and nothing between: the wires have no corner and no layer change but at the pins. |
| `klt gen-compose` | Exit 0, with `options.check_placement` on. 4 of 4 nets routed and every leg `routed`: `TAILP` 1.34 µm, `TAILN` 1.34 µm, `VBIAS` 2.01 µm, `VSS` 1.34 µm. `unrouted_nets: []`, `warnings: []`. Cell bbox (-2, -2) to (5.37, -0.39) µm. |
| `klt drc` | Exit 0. `status: clean`, 0 violations. 38 rules checked, 116 inapplicable, none unchecked or unknown. |
| `klt lvs` | Exit 0, `status: match`, 0 errors. All 4 devices, 9 nets and 9 pins matched. 4 warnings: one `device.body_unverified`, two `topology` for the unused `pfet` and `pnp` classes, and `topology.top_level_pins_anchored`. |

`TAILP` and `TAILN` are drawn as mirror images: `klt` reports 1.3399999999999999 µm
and 1.3400000000000003 µm, which differ by floating-point roundoff, far
inside the one database unit the script allows. No stub length is added,
because each path's waypoints are the pins themselves and `klt` draws a
backbone from waypoint to waypoint: `route_length_um` is the planner's own
wire length. The [`route.json`](../fixtures/routed-pair/results/route.json)
recorded beside the `klt` answers is the router's report, `mirrored` flags
included.

### What the case does not show

- **A net of more than two pins, a corner or a layer change between pins.**
  Every net here is a straight two-pin path, so the committed request uses
  `waypoints_um` only. `legs[]`, corner waypoints and plane-bearing waypoints
  are covered by the emitter's tests on hand-drawn routes, not by a `klt` run.
- **The placement is not chosen for routability, but for the uniform
  lattice.** The
  compacted packing puts `m1`, `t1`, the axis, `t2`, `m2` in a row, and the
  gaps it leaves are what make every pin a grid node. A tail drawn as one
  self-symmetric block between the pair is stacked above or below it instead,
  with its source and drain ports a whole device height from the pair's, and
  the only pitch holding both rows is 0.005 µm, far finer than the wires
  allow. That is why the tail is split into a pair. Pin tracks remove this
  limit; the recorded case predates them.
- **The routes are shorter than `klt`'s own.** The planner's `TAILP` is
  1.34 µm against `klt`'s 19 µm `N1` above, but the two cases are different
  circuits; the comparison to make is that no net here climbs a plane.
- **Bodies, pins and rule coverage.** The layout draws no substrate tap, so
  `body_verification.status` is `unverified`; the pins are labels, not routes
  to an edge; and `klt drc` ran the curated `sky130` deck, a subset of the
  PDK's rules.

### Regenerating

```sh
cargo build -p analog-pcell
scripts/klt-emit.py check --case fixtures/routed-pair
scripts/klt-emit.py update --case fixtures/routed-pair
scripts/klt-emit.py selftest --case fixtures/routed-pair
```

The exit codes are those of the other solver-placed cases. For a case whose
problem routes, `check` and `update` also run `analog-pcell route` between
`place` and `emit`, record the router's report as `results/route.json` and
compare it, and refuse the result when a leg `klt` reports for a named path
is not `routed`, or when the two nets of a `mirrored` pair differ in
`route_length_um` by more than one database unit. `selftest` places and
routes again without `klt`, requires the fresh route report to equal the
committed one and at least one pair to be mirrored, and checks that the
length comparison tells a leg not drawn and a pair of unequal length apart.

## The routed OTA case

The circuit of [the solver-placed OTA](#the-solver-placed-five-transistor-ota-case),
with the planner's own routes drawn, under
[`fixtures/routed-ota/`](../fixtures/routed-ota/). The pins of the toolchain
and PDK, the five blocks, the layout plan, the reference netlist, the four
labelled pins and the axes and nets (from
[`fixtures/placed-ota.shared.json`](../fixtures/placed-ota.shared.json)) are
those of `placed-ota`, which stays as the baseline that `klt` routes itself.

### Problem and layer mapping

[`problem.json`](../fixtures/routed-ota/problem.json) keeps each `bbox` and
pin position of the generated blocks, puts every pin on `li1` and makes every
block obstruct `li1`. `min_spacing` is 1.0 µm (0.5 µm in `placed-ota`), the
PMOS pair keeps its 1.3 µm, and the outline is (-1.5, -1.5) to (12, 14) µm.
The grid has pitch 0.34 µm with its origin at (0.04, 0.04) µm and
`pin_tracks`. There are no `routing.pairs`; `route_unpaired` routes all four
nets and `max_order_attempts` is 120.

| Problem | `klt` role in `compose-setup.json` | Stream layer | Width | Spacing | Landing pad |
| --- | --- | --- | --- | --- | --- |
| `li1` | `metal` | 67/20 | 0.17 µm | 0.17 µm | 0.42 µm |
| `met1` | `metal2` | 68/20 | 0.17 µm | 0.14 µm | 0.42 µm |
| via | `klt`'s own | 67/44 | 0.17 µm cut | | |

The sheet resistance is 125 mΩ per square on both layers and a via is 9.5 Ω.
The stream layers are in `case.json` as `drawn_layers`. In the composed stream
every layer change has a 0.42 µm square on 67/20 and on 68/20 about a 0.17 µm
cut on 67/44, every path is 0.17 µm wide, and the check below requires exactly
that. The pad is `klt`'s for this request ([Landing pads](#landing-pads)).
The spacings are what the router and `klt drc` hold the routes to; they are
not fields of the `klt` request.

### Results as recorded

Recorded by `scripts/klt-emit.py update --case fixtures/routed-ota` with the
pinned build, from the placement `place --seed 7 --moves 20000` finds
(`moves_used` 2516, area 39 412 800 and wirelength 23 755 database units).

| Block | Origin (µm) | Orientation |
| --- | --- | --- |
| `m1` | (0.965, -1.35) | `none` |
| `m2` | (0.965, 4.59) | `mirror_y` |
| `m3` | (-1.35, 5.89) | `none` |
| `m4` | (2.43, 5.89) | `mirror_x` |
| `m5` | (-1.375, 0.71) | `none` |

The order search ends `routed` on attempt 5 of at most 120, with the unpaired
order `TAIL`, `VOUT`, `N1`, `VDD`. The shared order (`VOUT`, `VDD`, `N1`,
`TAIL`) stays in the problem and the request. `selftest` replays the found
order as [`formats.md`](formats.md#routing) says and requires the same routes.
The route check is satisfied, and every route runs on `met1`, with a layer
change at pins and nowhere else.

| Net | Planner length (µm) | Model resistance (µΩ) | Request | `klt` legs (µm) |
| --- | --- | --- | --- | --- |
| `VOUT` | 2.595 | 20 908 088 | one path | 2.595 |
| `VDD` | 7.74 | 24 691 176 | one path | 7.74 |
| `N1` | 15.8 | 49 617 647 | three `legs[]` | 11.515, 13.11, 15.8 |
| `TAIL` | 6.61 | 33 360 294 | two `legs[]` | 4.94, 3.73 |

The legs of a tree share its trunk, so their lengths sum to more than the
planner's length. `klt` draws one pin via per leg, so the stream has 14 cuts
for the 11 layer changes: the extra three coincide at the shared first pins of
`N1` and `TAIL`.

**N1 and VOUT are not mirrored.** They are the drain nets of the two mirrored
pairs, but `N1` also joins both mirror gates, so its four pins cannot reflect
onto `VOUT`'s two. The router mirrors only whole net pairs, so the case
declares none and each net is routed on its own. The resistance mismatch is
49 617 647 - 20 908 088 = **28 709 559 µΩ**. Each term is the router's value,
rounded half up to a whole µΩ; the difference of the unrounded values,
28 709 558.8, rounds to the same number. These are the planner's resistance
model on its centrelines, not an extraction of the layout.

| Stage | Result |
| --- | --- |
| `klt gen-compose` | Exit 0, with `options.check_placement` on. 4 of 4 nets and all 7 legs `routed`, `unrouted_nets: []`, `warnings: []`. Reported cell bbox (-1.5, -1.5) to (2.58, 8.16) µm, which is the blocks'; the `VDD` wire runs above it, to y = 8.285 µm. |
| `klt drc` | Exit 0, `status: clean`, 0 violations. 46 rules checked, 108 inapplicable, none unchecked or unknown. The text layers 67/5 and 68/5 have no rule. |
| `klt lvs` | Exit 0, `status: match`, 0 errors. 5 devices, 11 nets and 9 pins matched with top-level pins anchored. 4 warnings: two `device.body_unverified`, two `topology`. |

`klt drc` ran the curated `sky130` deck, a subset of the PDK's rules. The
layout has no substrate tap or well tie, so `body_verification.status` is
`unverified`. LVS compared `L` and `W`, not `AS`, `AD`, `PS` or `PD`. The pins
are labels, not routes to an edge.

### What the drawing is checked against

`klt` reports whether a leg was drawn and how long it is, not where it runs.
With `drawn_layers` in `case.json`, `scripts/klt-emit.py` also reads the
composed top cell's own GDSII paths and boundaries
([`klt-drawn.py`](../scripts/klt-drawn.py)), records them as
[`results/drawn.json`](../fixtures/routed-ota/results/drawn.json), and
requires, layer by layer, that they cover exactly the area `outcome.routes`
asks for: each wire at its width, the square filled where a horizontal and a
vertical wire of a net meet, the pads and the cuts. It also requires metal on
the pin's layer at every pin of a routed net, and both ends of every drawn path
on terminals of one net on that path's layer. A pin is a terminal on its own
layer, and a via is a terminal on both routing layers. This lets a route
change layer away from a pin and be drawn as one path per layer.
The [drawing self-test](../scripts/klt-drawn.py) covers this split. Comparing
area counts shared trunk segments and repeated pin vias once.

`selftest` needs no `klt`. It compares the recorded drawing with a fresh route,
then moves one path of each net in turn by (10, 10) database units, which
changes no length and no `routed` flag, and requires every message to name
that net.

### Regenerating

```sh
cargo build -p analog-pcell
scripts/klt-emit.py check --case fixtures/routed-ota
scripts/klt-emit.py update --case fixtures/routed-ota
scripts/klt-emit.py selftest --case fixtures/routed-ota
scripts/shared-constraints.py check
```

[gen-families]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen.md#pdk-family-support-phase-2-generators

[gen-request]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen.md#request
[gen-response]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen.md#response
[gen-fields]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen.md#top-level-fields
[gen-ports]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen.md#ports-entries
[gen-hints]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen.md#drc_hints-fields
[gen-dbu]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen.md#output-database-unit-dbu
[gen-mos]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen.md#mos_array-family-1-matched-transistor-array
[gen-semantics]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen.md#semantics-and-guarantees
[compose-request]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#request
[compose-response]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#response
[compose-fields]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#top-level-fields
[compose-blocks]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#blocks-entries
[compose-hints]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#drc_hints-fields
[compose-explicit]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#explicit-placement-a-two-dimensional-floorplan-321
[compose-hint]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#which-hint-the-advisory-reads-and-the-two-legitimate-violations-2638
[compose-trusted]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#a-declared-bbox_um-is-trusted-not-verified-1679
[compose-gate]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#opt-in-placement-gate-optionscheck_placement-6942
[compose-orientation]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#block-orientation-mirrorrotate-1166
[compose-rings]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#known-limitations-found-during-phase-3-bring-up-196
[compose-planes]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#per-net-routing-planes-connectivitylayer_role-1655
[compose-legs]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#known-limitations-found-during-phase-3-bring-up-196
[compose-exits]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/gen-compose.md#exit-codes-and-errors
[drc-request]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/drc.md#request-document
[drc-fields]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/drc.md#top-level-fields
[drc-coverage]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/drc.md#coverage
[deck-rules]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/deck.md#klt-deck-rules
[drc-exits]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/drc.md#exit-codes
[lvs-request]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/lvs.md#request
[lvs-response]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/lvs.md#response
[lvs-fields]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/lvs.md#top-level-fields
[lvs-exits]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/cli/lvs.md#exit-codes
[contract-provenance]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/json-contract.md#shared-provenance-block
[contract-streams]: https://github.com/2AMLogic/klayout-tools/blob/v0.10.10/docs/json-contract.md#stream-stability-contract-layout-stream-bytes-are-not-stable-across-klt-versions

## The routed OTA case on `gf180mcu`

The circuit of [the solver-placed OTA on `gf180mcu`](#the-solver-placed-ota-on-gf180mcu),
with the planner's own routes drawn, under
[`fixtures/routed-ota-gf180mcu/`](../fixtures/routed-ota-gf180mcu/). The
`klt`, KLayout, PDK and deck pins, the five blocks, the layout plan and the
shared axes, nets and `tap_ties` are those of `placed-ota-gf180mcu`, which
stays as the baseline that `klt` routes itself.

**The bodies are tied, as in the baseline, by the planner's routes.** All four
tap pads of each block are pins: `M3`'s and `M4`'s on `VDD` with the two PMOS
sources, and `M1`'s, `M2`'s and `M5`'s on `VSS` with the `M5` source. `VSS` is
therefore a routed net rather than a label, and the labelled pins are `VINP`,
`VINN` and `VBIAS`. The [reference netlist](../fixtures/routed-ota-gf180mcu/ota5.spice)
is the baseline's eight-port circuit.

### Problem and layer mapping

[`problem.json`](../fixtures/routed-ota-gf180mcu/problem.json) keeps each
`bbox` and pin position, the tap pads included, puts every pin on `Metal1` and
makes every block obstruct `Metal1`. `min_spacing` (0.7 µm) and the PMOS pair spacing (1.4 µm)
are the baseline's. The outline is (-2, -2) to (20, 26) µm. The grid has pitch
0.72 µm, origin (0.41, 0.02) µm and `pin_tracks`. There are no `routing.pairs`;
`route_unpaired` routes all five nets, `max_order_attempts` is 120 and
[`reserve_pin_pads`](formats.md#routing) is `true`.

| Problem | `klt` role in `compose-setup.json` | Stream layer | Width | Spacing in the problem | Deck width, spacing | Landing pad |
| --- | --- | --- | --- | --- | --- | --- |
| `Metal1` | `metal` | 34/0 | 0.28 µm | 0.23 µm | 0.23, 0.23 µm | 0.42 µm |
| `Metal2` | `metal2` | 36/0 | 0.28 µm | 0.28 µm | 0.28, 0.28 µm | 0.42 µm |
| via | `klt`'s own | 35/0 | 0.26 µm cut | | 0.26 µm cut | |

The stream layers are in `case.json` as `drawn_layers`. `Metal1` is wider than
the deck requires because a wire may not be narrower than the via. The pads
and cuts were measured from the composed stream: at every layer change `klt`
draws a 0.42 µm square on 34/0 and on 36/0 about a 0.26 µm square on 35/0.
This is a measurement for this request and build ([Landing pads](#landing-pads)).
The sheet resistance of 90 mΩ per square and the via resistance of 4.5 Ω are
illustrative inputs to the router's resistance report, not PDK values.

**`Metal2` spacing is the deck's 0.28 µm.** An earlier record kept 0.34 µm
because, at 0.28 µm, `klt gen-compose` refused two `N1` legs next to a `VDD`
pad. The planner was at fault: neither its router nor its check drew the
square a path fills at a bend, so both accepted routes with that square 0.24 µm
from the pad on each axis. Both draw it now ([Issue #75](https://github.com/2AMLogic/analog-pcell/issues/75)),
and the case routes at the deck's spacing.

**The tap ties need reserved pads and another lattice origin.** With both, the
order search routes the five nets. Without `reserve_pin_pads`, all 63 orders it
attempts or rules out fail; with it, but on the origin (0.41, 0.18) µm this
case used before the ties, the search ends the same way after 54 attempts. The
origin was chosen by trying. To reproduce either failure, make that one change
in a copy of `problem.json` and run `analog-pcell route` on it with the
placement `place --seed 7 --moves 20000` finds.

### Results as recorded

Recorded by `scripts/klt-emit.py update --case fixtures/routed-ota-gf180mcu`
with the pinned build, from the placement `place --seed 7 --moves 20000` finds
(`moves_used` 2516, area 158 695 200 and wirelength 64 040 database units).
The arrangement, orientations, area and wirelength are the baseline's; the
outline moves the origins.

| Block | Origin (µm) | Orientation |
| --- | --- | --- |
| `m1` | (3.36, -0.77) | `none` |
| `m2` | (3.36, 7.93) | `mirror_y` |
| `m3` | (-0.78, 11.09) | `none` |
| `m4` | (6.26, 11.09) | `mirror_x` |
| `m5` | (-0.98, 2.37) | `none` |

The order search ends `routed` on attempt 4 of at most 120, with the unpaired
order `TAIL`, `VOUT`, `N1`, `VDD`, `VSS`. The route check is satisfied and
`not_routed_count` is 0. Most of the wire is on `Metal2`; `VDD` and `VSS` also
run on `Metal1`, and each of them changes layer twice away from a pin.

| Net | Pins | Planner length (µm) | Model resistance (µΩ) | Request | Sum of `klt` leg lengths (µm) |
| --- | --- | --- | --- | --- | --- |
| `VOUT` | 2 | 4.28 | 10 375 714 | one path | 4.28 |
| `VDD` | 10 | 30.51 | 63 806 786 | nine `legs[]` | 77.90 |
| `N1` | 4 | 25.90 | 26 325 000 | three `legs[]` | 66.50 |
| `TAIL` | 3 | 11.61 | 17 231 786 | two `legs[]` | 15.50 |
| `VSS` | 13 | 43.00 | 81 321 429 | twelve `legs[]` | 113.66 |

The legs of a tree share its trunk, so their lengths sum to more than the
planner's length. The stream has 64 cuts and 36 landing pads on each metal for
36 layer changes, since `klt` also draws one pin via per leg. As on `sky130`,
`N1` and `VOUT` are not mirrored.

| Stage | Result |
| --- | --- |
| `klt gen-compose` | Exit 0, with `options.check_placement` on. 5 of 5 nets and all 27 legs `routed`, `unrouted_nets: []`, `warnings: []`. Reported cell bbox (-2, -2) to (7.48, 14.74) µm, which is the blocks'. |
| `klt drc` | Exit 0, `status: clean`, 0 violations. 43 of the deck's 128 rules ran, 85 were inapplicable, none unchecked or unknown. The text layers 34/10 and 36/10 have no rule. |
| `klt lvs` | Exit 0, `status: match`, 0 errors. All 5 devices, 8 nets and 8 pins matched with top-level pins anchored, and `body_verification.status` is `verified`. 2 warnings: one `topology` and one `topology.top_level_pins_anchored`. |

As for the baseline, `case.json` lists two wrong references under
`lvs_mismatches`, recorded in
[`results/lvs-mismatches.json`](../fixtures/routed-ota-gf180mcu/results/lvs-mismatches.json):

| Change to the reference | `klt lvs` |
| --- | --- |
| `M3` body from `VDD` to `VSS` | `mismatch`, 4 errors |
| `M1` body from `VSS` to `VDD` | `mismatch`, 5 errors |

**LVS alone does not show that the NMOS taps are wired**, since the substrate
joins them whether or not `VSS` reaches them. That every tap pad is wired rests
on the route check, on `klt gen-compose` reporting each leg to it `routed`, and
on the shape-by-shape comparison of the stream with the routes.

`clean` has the scope [the baseline states](#what-the-case-does-not-show-2):
a curated subset of the PDK's rules, not signoff. `verified` is a statement
about the compared body nets, not about tap distance or latch-up. LVS compared
`L` and `W` only. The pins are labels or routed nets inside the cell, not
routes to an edge. The drawing is checked as
[on `sky130`](#what-the-drawing-is-checked-against).

### Regenerating

```sh
cargo build -p analog-pcell
scripts/klt-emit.py check --case fixtures/routed-ota-gf180mcu
scripts/klt-emit.py update --case fixtures/routed-ota-gf180mcu
scripts/klt-emit.py selftest --case fixtures/routed-ota-gf180mcu
scripts/shared-constraints.py check
```

## The routed OTA case on `sg13g2`

The circuit of [the solver-placed OTA on `sg13g2`](#the-solver-placed-ota-on-sg13g2)
with the planner's own routes drawn, under
[`fixtures/routed-ota-sg13g2/`](../fixtures/routed-ota-sg13g2/). The pins of
the toolchain and PDK, the five blocks, the layout plan, the reference
netlist, the four labelled pins and the axes and nets (from
[`fixtures/placed-ota.shared.json`](../fixtures/placed-ota.shared.json)) are
those of `placed-ota-sg13g2`, which stays as the baseline that `klt` routes
itself.

### Problem and layer mapping

[`problem.json`](../fixtures/routed-ota-sg13g2/problem.json) keeps each
`bbox` and pin position, puts every pin on `Metal1` and makes every block
obstruct `Metal1`. `min_spacing` stays 1.1 µm and the PMOS pair keeps its
1.9 µm, which is what holds the two n-wells past the unchecked `NW.b1`
(1.80 µm). The outline is (-1.5, -1.5) to (12, 14) µm. The grid has pitch
0.41 µm with its origin at (0, 0) and `pin_tracks`. There are no
`routing.pairs`; `route_unpaired` routes all four nets,
`max_order_attempts` is 120 and `reserve_pin_pads` is `true`.

| Problem | `klt` role in `compose-setup.json` | Stream layer | Width | Spacing | Landing pad |
| --- | --- | --- | --- | --- | --- |
| `Metal1` | `metal` | 8/0 | 0.20 µm | 0.18 µm | 0.42 µm |
| `Metal2` | `metal2` | 10/0 | 0.20 µm | 0.21 µm | 0.42 µm |
| via | `klt`'s own | 19/0 | 0.19 µm cut | | |

The width is `Metal2`'s minimum, which `klt` requires of a `Metal1` path that
climbs to it; the spacings are each layer's `metalN.space.1`. The sheet
resistances are 135 and 103 mΩ per square and a via is 20 Ω, the values of
`RESISTANCE` for `Metal1`, `Metal2` and `Via1` in the pinned PDK's
`libs.ref/sg13g2_stdcell/lef/sg13g2_tech.lef`.

The pad is `klt`'s for this request ([Landing pads](#landing-pads)): in the
composed stream every layer change has a 0.42 µm square on 8/0 and on 10/0
about a 0.19 µm cut on 19/0. The `drawn_layers` comparison requires exactly
that.

### Why the pin pads are reserved

A block obstructs `Metal1`, so every pin is left through a via and has a pad
on both layers. The `VDD` pin of a PMOS block and its `N1` drain pin are
0.67 µm apart. Without the reservation the first of `VDD` and `N1` to be
routed runs a wire where the other then needs its pad: the order search ends
`all_orders_failed`, and `N1` and `VDD` alone have no route in either order.
With [`reserve_pin_pads`](formats.md#routing) the first order routes. The
test `reserving_pin_pads_routes_an_ota_that_no_net_order_routes` in
[`route_via_pad.rs`](../analog-pcell/tests/route_via_pad.rs) holds both
results on this problem file. The field is off by default, and no other
case sets it.

### Results as recorded

Recorded by `scripts/klt-emit.py update --case fixtures/routed-ota-sg13g2`
with the pinned build, from the placement `place --seed 7 --moves 20000`
finds (`moves_used` 2517, area 51 497 600 and wirelength 26 580 database
units, as in `placed-ota-sg13g2`; the outline moves its origin).

| Block | Origin (µm) | Orientation |
| --- | --- | --- |
| `m1` | (0.69, -1.5) | `none` |
| `m2` | (0.69, 4.54) | `mirror_y` |
| `m3` | (-1.19, 5.95) | `none` |
| `m4` | (3.51, 5.95) | `mirror_x` |
| `m5` | (-1.5, 0.56) | `none` |

The order search ends `routed` on attempt 1, in the shared order, and the
route check is satisfied.

| Net | Planner length on `Metal1` / `Metal2` (µm) | Layer changes | Model resistance (µΩ) | Request | `klt` legs (µm) |
| --- | --- | --- | --- | --- | --- |
| `VOUT` | 0 / 3.47 | 2 | 41 787 050 | one path | 3.47 |
| `VDD` | 0 / 5.32 | 2 | 42 739 800 | one path | 5.32 |
| `N1` | 0 / 23.145 | 4 | 91 919 675 | three `legs[]` | 9.33, 19.695, 16.085 |
| `TAIL` | 7.56 / 5.36 | 5 | 107 863 400 | two `legs[]` | 10.24, 3.58 |

The legs of a tree share its trunk, so their lengths sum to more than the
planner's. `klt` draws a pin via per leg, so the stream has 16 cuts at 13
places. `klt` draws one path per layer between layer changes, so a drawn path
may end at a layer change of its net as well as at a pin.

`VOUT` and `N1`, the drain nets of the mirrored pairs, are not mirrored, for
the reason given for [the `sky130` case](#the-routed-ota-case). Their
resistance mismatch is 91 919 675 - 41 787 050 = **50 132 625 µΩ** in the
planner's model on its centrelines, not an extraction.

| Stage | Result |
| --- | --- |
| `klt gen-compose` | Exit 0, with `options.check_placement` on. 4 of 4 nets and all 7 legs `routed`, `unrouted_nets: []`, `warnings: []`. Reported cell bbox (-1.5, -1.5) to (3.82, 8.18) µm, which is the blocks'. |
| `klt drc` | Exit 0, `status: clean`, 0 violations. 30 of the deck's 68 rules ran, 38 were inapplicable and 7 rules of the PDK are listed as unchecked. |
| `klt lvs` | Exit 0, `status: match`, 0 errors. 5 devices, 11 nets and 9 pins matched with top-level pins anchored. 3 warnings: two `device.body_unverified` and one `topology.top_level_pins_anchored`. |

### What the case does not show

- **The bodies are tied to nothing**, and the NFET blocks have no `nSD`
  implant, as in [`placed-ota-sg13g2`](#the-solver-placed-ota-on-sg13g2);
  `body_verification.status` is `unverified`.
- **A partial rule set.** The curated deck does not check `NW.b1`, which the
  1.9 µm PMOS spacing meets by constraint, nor the other unchecked and
  unmodelled rules listed for the placed case.
- **Device size only.** LVS compared `L` and `W`.
- **Pins are labels**, not routes to an edge of the cell.
- **One build.** `klt` 0.10.10 only.

### Regenerating

```sh
cargo build -p analog-pcell
scripts/klt-emit.py check --case fixtures/routed-ota-sg13g2
scripts/klt-emit.py update --case fixtures/routed-ota-sg13g2
scripts/klt-emit.py selftest --case fixtures/routed-ota-sg13g2
scripts/shared-constraints.py check
```

`PDK_ROOT` points at the pinned IHP-Open-PDK, as for
[the placed case](#the-solver-placed-ota-on-sg13g2).

## The routed tail case

A net of four pins with corners next to its layer changes, routed with the
pads `klt` draws, under [`fixtures/routed-tail/`](../fixtures/routed-tail/).
It runs as the case above does, with `--case fixtures/routed-tail`.

The blocks are those of the routed input pair case. The circuit differs in
one thing: the two tail nets are one, `TAIL`, joining `m1.U0_D`, `t1.U0_S`,
`t2.U0_S` and `m2.U0_D` ([`tail.spice`](../fixtures/routed-tail/tail.spice)).
The problem has no `routing.pairs`; `route_unpaired` routes `VSS`, `VBIAS`
and `TAIL`, in that order. Both layers state `via_pad: 420`
([Landing pads](#landing-pads)). The grid has `pin_tracks`, with the lattice's
origin at `y = 240`: `TAIL` has to pass over `VSS`, and only a track between
-1.17 µm and -1.035 µm clears the pads of both `VSS` below and `VBIAS` above.

`TAIL` leaves the straight line between `t1.U0_S` and `t2.U0_S` at those two
layer changes, climbs to y = -1.1 µm, and crosses over `VSS` there, 12.74 µm
in all.

| Stage | Result |
| --- | --- |
| `klt gen-compose` | Exit 0. 3 of 3 nets routed and every leg `routed`: `VSS` 1.34 µm, `VBIAS` 2.01 µm, `TAIL` 12.74 µm over its three legs. `unrouted_nets: []`, `warnings: []`. |
| `klt drc` | Exit 0, `status: clean`, 0 violations. 38 rules checked, 116 inapplicable. |
| `klt lvs` | Exit 0, `status: match`. 4 devices, 8 nets and 8 pins matched. The same 4 warnings as the routed input pair case. |

The same case with `via_pad` removed is not drawn: the planner routes `TAIL`
closer to `VSS` and reports it clean, and `klt gen-compose` leaves two legs of
`TAIL` unrouted, each because it "comes within 0.14um of already-routed net
'VSS'".

The net order was chosen by hand: with `TAIL` first, `VSS` has no route. The
OTA's routes also depend on the order, which
[the routed OTA case](#the-routed-ota-case) leaves to the order search. The
limits on rule coverage, bodies and pins are those of the routed input pair
case.

```sh
cargo build -p analog-pcell
scripts/klt-emit.py check --case fixtures/routed-tail
scripts/klt-emit.py update --case fixtures/routed-tail
scripts/klt-emit.py selftest --case fixtures/routed-tail
```
