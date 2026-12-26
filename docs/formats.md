# Documents and checks

`analog-pcell check` judges a **placement** against a **problem**, which refers
to a `klayout-tools` **layout plan** for the matching intent.

```sh
analog-pcell check --problem problem.json --placement placement.json
```

| Exit status | Meaning |
| --- | --- |
| 0 | Every checked constraint holds. The report is on standard output. |
| 1 | At least one is broken. The report is on standard output. |
| 2 | The inputs could not be checked. The error is on standard error. |

Complete examples are in
[`analog-pcell/tests/fixtures/`](../analog-pcell/tests/fixtures).

## Conventions

- Every length and coordinate is an integer number of database units. `dbu_nm`
  states the unit in nanometres. The layout plan and `klt gen-compose` use
  micrometres, so a caller converts.
- Coordinates and distances are limited to 2^30 in magnitude (`twice_position`
  to 2^31), so all arithmetic is exact in 64 bits.
- Records, including each document itself, must be JSON objects, and `axis`,
  `edge` and `orientation` must be strings. Positional arrays and tagged
  objects are errors.
- Unknown fields in the problem and placement documents are errors. Errors name
  the document and the JSON path, for example
  `problem: blocks[1].colour: unknown field ...`.
- The layout plan belongs to `klayout-tools`
  (`klt.layout_plan.request/1`). Only `schema`, `device_groups[].id`,
  `encloses`, `orientation`, `rows` and `abutment` are read. Everything else is
  ignored, and the plan is not validated: `klayout-tools` does that.
  Both `schema` and `device_groups[].orientation` may be omitted. When
  supplied, each must be a JSON string. An explicit `null` is an error.

## Problem document (`analog-pcell.problem/1`)

| Field | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | `"analog-pcell.problem/1"` |
| `dbu_nm` | yes | Database unit in nanometres, at least 1. |
| `layout_plan` | yes | Path of the layout plan, relative to the problem file. |
| `blocks[]` | yes | Exactly one per `device_groups[].id` of the plan. |
| `blocks[].id` | yes | The device group id. |
| `blocks[].bbox` | yes | `{x0, y0, x1, y1}` in the block's local frame, with `x0 < x1` and `y0 < y1`. It need not start at `(0, 0)`. |
| `blocks[].pins[]` | no | `{name, x, y}` in the same frame. Recorded for later steps; no check uses them. |
| `min_spacing` | no (0) | Required gap between any two blocks. |
| `spacings[]` | no | `{a, b, min}`: replaces `min_spacing` for that pair, in either order. `min: 0` allows abutment. |
| `symmetry_axes[]` | no | `{id, axis, pairs, self_symmetric}`. `axis` is `"vertical"` or `"horizontal"`; `pairs` is a list of `{a, b}`; `self_symmetric` is a list of block ids. A block appears at most once per axis. |
| `proximity_groups[]` | no | `{id, blocks, max_gap}` with at least two blocks. |
| `alignments[]` | no | `{id, edge, blocks}` with at least two blocks. `edge` is `left`, `right`, `bottom`, `top`, `center_x` or `center_y`. |
| `keep_outs[]` | no | `{id, rect}`, the rectangle being in the placed frame. It applies to every block. |

## Placement document (`analog-pcell.placement/1`)

| Field | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | `"analog-pcell.placement/1"` |
| `dbu_nm` | yes | Must equal the problem's. |
| `blocks[]` | yes | `{id, x, y, orientation}` for every block, once. |
| `axes[]` | when the problem has axes | `{id, twice_position}` for every symmetry axis, once. |

`orientation` is `none` (default), `mirror_x` (negate x), `mirror_y` (negate y)
or `rotate_180`, as in `klt gen-compose`. A block is oriented about its local
`(0, 0)` and then translated by `(x, y)`.

`twice_position` is twice the axis coordinate, so that an axis on a half
database unit is exact. The axis position is part of the placement because a
solver chooses it. Without a stated position, moving one block of a lone pair
would only move the implied axis.

## Checks

All checks use each block's placed bounding box.

| Kind | Rule | `quantity` |
| --- | --- | --- |
| `overlap` | No two blocks share area. Touching edges or corners is not overlap. | `overlap_area` |
| `spacing` | The gap is at least the pair's minimum. The gap is the larger of the horizontal and vertical separations, 0 when touching. It never exceeds the Euclidean distance, so it is the stricter rule at corners. An overlapping pair has a gap of 0, so with a positive minimum it is reported as both `overlap` and `spacing`; with a minimum of 0, as `overlap` only. | `gap` |
| `symmetry`, pair | For a vertical axis: the doubled x centres of `a` and `b` sum to `2 * twice_position`; their y centres, widths and heights are equal; and `b` is oriented as the mirror image of `a`. A horizontal axis swaps x and y. | `twice_center_sum`, `twice_center_offset`, `width_difference`, `height_difference`, `orientation` |
| `symmetry`, self | The doubled centre across the axis equals `twice_position`. Any orientation is allowed. | `twice_center` |
| `proximity` | The gap (as for `spacing`) between every two members is at most `max_gap`. | `gap` |
| `alignment` | Every block's named edge or centre is on the same line as the first block's. Centres are compared doubled. | `edge_position`, `twice_center_position` |
| `keep_out` | No block shares area with the rectangle. Touching is allowed. | `overlap_area` |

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
alignment, keep-out, and follow document order within a group. The same inputs
give the same bytes. `relation` is `equal`, `at_least` or `at_most`.
`constraint` is absent for `overlap` and `spacing`.

## What is not checked

- The plan's `rows`, `abutment` and group `orientation`. When present they are
  named in `unchecked`, and `satisfied` says nothing about them.
- The plan's `topology`, which concerns the inside of a block.
- **Enclosure is not supported.** A plan with a non-empty `encloses` (a guard
  ring) is an error, because a ring cannot be judged by its bounding box.
- Design rules. `klt drc` and `klt lvs` remain the authority on drawn geometry.
