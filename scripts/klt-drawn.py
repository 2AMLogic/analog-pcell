"""Read the wires `klt gen-compose` drew and compare them with the planner's routes.

The `klt` reports give each path's length and whether it was drawn, not where.
A path can move and keep its length, so `klt-emit.py` reads the composed
stream itself for a case whose `case.json` has `drawn_layers`, the GDSII
`layer/datatype` of each routing layer of the problem and, as `via`, of the
via cut. The GDSII stream format is read directly; only the composed top
cell's own elements are kept, which are the routes and their pads (the blocks
are references, and the labels are text).

The record (`results/drawn.json`) holds, in problem database units,

    paths   each PATH element: layer, width and centreline points
    boxes   each BOUNDARY element: layer, x0, y0, x1, y1

Only what `klt` draws for these cases is accepted: axis-aligned paths with
flush ends and rectangular boundaries. Anything else is an error.

The comparison is of covered area, layer by layer, so it does not depend on how
a tree is cut into paths, on a trunk two paths both draw, or on a via `klt`
draws once per path at a shared pin. What the routes ask for is each wire at
its width, the square `klt` fills where a horizontal and a vertical wire of a
net meet, a landing pad on both layers at each layer change and the cuts.
Both ends of a drawn path must be terminals of one net on its layer.
"""

import struct
import sys

BOUNDARY, PATH, SREF, AREF, TEXT = 0x08, 0x09, 0x0A, 0x0B, 0x0C
UNITS, STRNAME, ENDEL, LAYER, DATATYPE, WIDTH, XY, PATHTYPE = 0x03, 0x06, 0x11, 0x0D, 0x0E, 0x0F, 0x10, 0x21


class DrawnError(Exception):
    pass


def real8(data):
    """A GDSII eight-byte real: sign, base-16 exponent in excess 64, 56-bit mantissa."""
    (bits,) = struct.unpack(">Q", data)
    value = (bits & ((1 << 56) - 1)) / (1 << 56) * 16.0 ** (((bits >> 56) & 0x7F) - 64)
    return -value if bits >> 63 else value


def records(data):
    offset = 0
    while offset + 4 <= len(data):
        length, kind = struct.unpack_from(">HB", data, offset)
        if length == 0:
            return
        if length < 4 or offset + length > len(data):
            raise DrawnError(f"GDSII record of length {length} at byte {offset}")
        yield kind, data[offset + 4 : offset + length]
        offset += length


def read_drawn(data, cell, dbu_nm):
    """The record of the elements of `cell`, scaled to problem database units."""
    scale = None
    current = element = None
    found = False
    paths, boxes = [], []

    def units(value):
        scaled = value * scale
        if abs(scaled - round(scaled)) > 1e-6:
            raise DrawnError(f"stream coordinate {value} is not a whole number of problem database units")
        return round(scaled)

    for kind, body in records(data):
        if kind == UNITS:
            # Metres per stream database unit, over metres per problem unit.
            scale = real8(body[8:16]) / (dbu_nm * 1e-9)
        elif kind == STRNAME:
            current = body.rstrip(b"\0").decode("ascii")
            found = found or current == cell
        elif kind in (BOUNDARY, PATH, SREF, AREF, TEXT):
            element = {"kind": kind, "width": 0, "pathtype": 0}
        elif element is None:
            continue
        elif kind == LAYER:
            element["layer"] = struct.unpack(">h", body)[0]
        elif kind == DATATYPE:
            element["datatype"] = struct.unpack(">h", body)[0]
        elif kind == PATHTYPE:
            element["pathtype"] = struct.unpack(">h", body)[0]
        elif kind == WIDTH:
            element["width"] = struct.unpack(">i", body)[0]
        elif kind == XY:
            values = struct.unpack(f">{len(body) // 4}i", body)
            element["xy"] = list(zip(values[::2], values[1::2]))
        elif kind == ENDEL:
            if current == cell and element["kind"] in (BOUNDARY, PATH):
                if scale is None:
                    raise DrawnError("GDSII stream has no UNITS record")
                layer = f"{element['layer']}/{element['datatype']}"
                points = [[units(x), units(y)] for x, y in element["xy"]]
                if element["kind"] == PATH:
                    if element["pathtype"] != 0 or element["width"] <= 0:
                        raise DrawnError(f"path on {layer}: only flush ends and a positive width are read")
                    if any(a[0] != b[0] and a[1] != b[1] for a, b in zip(points, points[1:])):
                        raise DrawnError(f"path on {layer} is not axis-aligned")
                    paths.append({"layer": layer, "width": units(element["width"]), "points": points})
                else:
                    xs, ys = sorted({x for x, _ in points}), sorted({y for _, y in points})
                    corners = {(x, y) for x in xs for y in ys}
                    if len(points) != 5 or len(xs) != 2 or len(ys) != 2 or {tuple(p) for p in points} != corners:
                        raise DrawnError(f"boundary on {layer} is not a rectangle")
                    boxes.append({"layer": layer, "x0": xs[0], "y0": ys[0], "x1": xs[1], "y1": ys[1]})
            element = None
    if not found:
        raise DrawnError(f"GDSII stream has no cell '{cell}'")
    paths.sort(key=lambda p: (p["layer"], p["points"], p["width"]))
    boxes.sort(key=lambda b: (b["layer"], b["x0"], b["y0"], b["x1"], b["y1"]))
    return {"dbu_nm": dbu_nm, "paths": paths, "boxes": boxes}


# Rectangles below are (x0, y0, x1, y1) in half database units, so that the
# edges of a wire of odd width stay integers.


def centred(x, y, width, height):
    return (2 * x - width, 2 * y - height, 2 * x + width, 2 * y + height)


def wire(a, b, width):
    """A wire about the line from `a` to `b`, with no cap beyond its ends."""
    (x0, x1), (y0, y1) = sorted((a[0], b[0])), sorted((a[1], b[1]))
    across_x, across_y = (width, 0) if x0 == x1 else (0, width)
    return (2 * x0 - across_x, 2 * y0 - across_y, 2 * x1 + across_x, 2 * y1 + across_y)


def joins(segments):
    """The squares where a horizontal and a vertical wire meet; segments are (a, b, width)."""
    horizontal = [s for s in segments if s[0][1] == s[1][1]]
    vertical = [s for s in segments if s[0][0] == s[1][0]]
    for a, b, height in horizontal:
        for c, d, width in vertical:
            if min(a[0], b[0]) <= c[0] <= max(a[0], b[0]) and min(c[1], d[1]) <= a[1] <= max(c[1], d[1]):
                yield centred(c[0], a[1], width, height)


def drawn_shapes(drawn):
    """(layer, rectangle) for every drawn element."""
    for path in drawn["paths"]:
        segments = [(a, b, path["width"]) for a, b in zip(path["points"], path["points"][1:])]
        for segment in segments:
            yield path["layer"], wire(*segment)
        for before, after in zip(segments, segments[1:]):
            for square in joins([before, after]):
                yield path["layer"], square
    for box in drawn["boxes"]:
        yield box["layer"], tuple(2 * box[key] for key in ("x0", "y0", "x1", "y1"))


def wanted_shapes(problem, routes, layers):
    """(layer, rectangle, net) for everything the routes ask to have drawn."""
    model = problem["routing"]
    widths = {layer["id"]: layer["width"] for layer in model["layers"]}
    size = model["via"]["size"]
    for net in routes["nets"]:
        name = net["name"]
        for identifier, width in widths.items():
            segments = [
                ((s["x0"], s["y0"]), (s["x1"], s["y1"]), s.get("width", width))
                for s in net.get("segments") or []
                if s["layer"] == identifier
            ]
            for rectangle in [wire(*s) for s in segments] + list(joins(segments)):
                yield layers[identifier], rectangle, name
        for via in net.get("vias") or []:
            count = via.get("count", 1)
            for layer in model["layers"]:
                pad = layer.get("via_pad", size)
                yield layers[layer["id"]], centred(via["x"], via["y"], (count - 1) * size + pad, pad), name
            for index in range(count):
                x0 = 2 * via["x"] - count * size + 2 * index * size
                yield layers["via"], (x0, 2 * via["y"] - size, x0 + 2 * size, 2 * via["y"] + size), name


def placed_pin(problem, placement, block_id, pin_name):
    """One pin's position and layer in the placed frame."""
    block = next(b for b in placement["blocks"] if b["id"] == block_id)
    shape = next(b for b in problem["blocks"] if b["id"] == block_id)
    pin = next(p for p in shape["pins"] if p["name"] == pin_name)
    orientation = block.get("orientation", "none")
    x = -pin["x"] if orientation in ("mirror_x", "rotate_180") else pin["x"]
    y = -pin["y"] if orientation in ("mirror_y", "rotate_180") else pin["y"]
    return (x + block["x"], y + block["y"]), pin["layer"]


def uncovered(wanted, have):
    """For rectangles of one layer: the elementary cells of `wanted` that `have` leaves bare, by index."""
    xs = sorted({r[i] for r in wanted + have for i in (0, 2)})
    ys = sorted({r[i] for r in wanted + have for i in (1, 3)})
    column, row = {x: i for i, x in enumerate(xs)}, {y: i for i, y in enumerate(ys)}

    def cells(rectangle):
        x0, y0, x1, y1 = rectangle
        return {(i, j) for i in range(column[x0], column[x1]) for j in range(row[y0], row[y1])}

    covered = set().union(*(cells(r) for r in have)) if have else set()
    return {index: cells(r) - covered for index, r in enumerate(wanted)}


def overlap(a, b):
    return a[0] < b[2] and b[0] < a[2] and a[1] < b[3] and b[1] < a[3]


def differences(problem, placement, routes, drawn, layers):
    """One message per way the drawn elements differ from the routes, naming the net."""
    if drawn.get("dbu_nm") != problem["dbu_nm"]:
        return [f"drawn record is in units of {drawn.get('dbu_nm')!r} nm, the problem in {problem['dbu_nm']} nm"]
    messages = []
    wanted = list(wanted_shapes(problem, routes, layers))
    have = list(drawn_shapes(drawn))
    for layer in sorted({s[0] for s in wanted} | {s[0] for s in have}):
        asked = [(r, net) for at, r, net in wanted if at == layer]
        made = [r for at, r in have if at == layer]
        missing = uncovered([r for r, _ in asked], made)
        for net in sorted({asked[index][1] for index, cells in missing.items() if cells}):
            messages.append(f"net {net}: klt gen-compose left part of its route undrawn on {layer}")
        extra = uncovered(made, [r for r, _ in asked])
        stray = [made[index] for index, cells in extra.items() if cells]
        if stray:
            nets = {net for shape in stray for r, net in asked if overlap(shape, r)}
            for net in sorted(nets) or ["(none)"]:
                messages.append(f"net {net}: klt gen-compose drew metal outside its route on {layer}")

    terminals = {}
    routed = {net["name"] for net in routes["nets"]}
    for net in problem["nets"]:
        if net["name"] not in routed:
            continue
        for pin in net["pins"]:
            point, layer = placed_pin(problem, placement, pin["block"], pin["pin"])
            terminals[layers[layer], point] = net["name"]
            at = (2 * point[0], 2 * point[1])
            if not any(
                on == layers[layer] and r[0] <= at[0] <= r[2] and r[1] <= at[1] <= r[3] for on, r in have
            ):
                messages.append(f"net {net['name']}: nothing drawn on {layer} at pin {pin['block']}.{pin['pin']}")
    # A via terminates the path on each side of a layer change.
    for net in routes["nets"]:
        for via in net.get("vias") or []:
            point = (via["x"], via["y"])
            for layer in problem["routing"]["layers"]:
                terminals[layers[layer["id"]], point] = net["name"]
    for path in drawn["paths"]:
        ends = [terminals.get((path["layer"], tuple(path["points"][index]))) for index in (0, -1)]
        if None not in ends and ends[0] == ends[1]:
            continue
        # A path off its net's pins and layer changes is named after the ones it does reach, else after the routes it runs over.
        shapes = [r for _, r in drawn_shapes({"paths": [path], "boxes": []})]
        names = {n for n in ends if n} or {
            net for on, r, net in wanted if on == path["layer"] and any(overlap(shape, r) for shape in shapes)
        }
        for net in sorted(names) or ["(none)"]:
            messages.append(f"net {net}: a drawn path from {path['points'][0]} to {path['points'][-1]} does not join two of its pins or layer changes")
    return messages


def synthetic():
    """A route that changes layer twice away from its pins, drawn as one path per layer."""
    problem = {
        "dbu_nm": 1,
        "blocks": [{"id": "b", "bbox": {"x0": -200, "y0": -100, "x1": 200, "y1": 100}, "pins": [
            {"name": "p", "x": -100, "y": 0, "layer": "L1"}, {"name": "q", "x": 100, "y": 0, "layer": "L1"},
            {"name": "r", "x": 0, "y": 80, "layer": "L1"},
        ]}],
        "nets": [{"name": "n", "pins": [{"block": "b", "pin": "p"}, {"block": "b", "pin": "q"}]}],
        "routing": {"layers": [{"id": "L1", "width": 20}, {"id": "L2", "width": 20}], "via": {"size": 10}},
    }
    placement = {"schema": "analog-pcell.placement/1", "dbu_nm": 1, "blocks": [{"id": "b", "x": 0, "y": 0, "orientation": "none"}]}
    routes = {"nets": [{"name": "n", "segments": [
        {"layer": "L1", "x0": -100, "y0": 0, "x1": -40, "y1": 0},
        {"layer": "L2", "x0": -40, "y0": 0, "x1": 40, "y1": 0},
        {"layer": "L1", "x0": 40, "y0": 0, "x1": 100, "y1": 0},
    ], "vias": [{"x": -40, "y": 0}, {"x": 40, "y": 0}]}]}
    path = lambda layer, a, b: {"layer": layer, "width": 20, "points": [a, b]}
    pad = lambda layer, x: {"layer": layer, "x0": x - 5, "y0": -5, "x1": x + 5, "y1": 5}
    drawn = {
        "dbu_nm": 1,
        "paths": [path("1/0", [-100, 0], [-40, 0]), path("2/0", [-40, 0], [40, 0]), path("1/0", [40, 0], [100, 0])],
        "boxes": [pad(layer, x) for x in (-40, 40) for layer in ("1/0", "2/0", "1/2")],
    }
    return problem, placement, routes, drawn, {"L1": "1/0", "L2": "2/0", "via": "1/2"}


def selftest():
    """The split-path rule and the messages that name a net, without `klt`."""
    failures = 0
    passed = 0

    def report(ok, description, detail=""):
        nonlocal failures, passed
        if ok:
            passed += 1
            print(f"ok      {description}")
        else:
            failures += 1
            print(f"FAILED  {description}" + (f"\n        {detail}" if detail else ""), file=sys.stderr)

    problem, placement, routes, drawn, layers = synthetic()
    judge = lambda record, net_routes=routes: differences(problem, placement, net_routes, record, layers)
    pad = lambda layer, x: {"layer": layer, "x0": x - 5, "y0": -5, "x1": x + 5, "y1": 5}
    path = lambda layer, a, b: {"layer": layer, "width": 20, "points": [a, b]}
    off = "does not join two of its pins or layer changes"

    found = judge(drawn)
    report(not found, "a route drawn as one path per layer, meeting at its layer changes, is accepted", "\n        ".join(found))

    paths = list(drawn["paths"])
    paths[1] = dict(paths[1], points=[[x + 10, y + 10] for x, y in paths[1]["points"]])
    found = judge(dict(drawn, paths=paths))
    report(
        len(found) >= 2 and any(m.startswith("net n: ") and off in m and "[-30, 10] to [50, 10]" in m for m in found)
        and all(m.startswith("net n:") for m in found),
        "a split path moved off its layer changes is named after its net, as is the metal it left",
        "\n        ".join(found),
    )

    found = judge(dict(drawn, paths=paths[:1] + paths[2:]))
    report(
        found == [f"net n: klt gen-compose left part of its route undrawn on 2/0"],
        "a missing path names its net and the layer left bare",
        "\n        ".join(found),
    )

    found = judge(dict(drawn, boxes=drawn["boxes"] + [dict(pad("1/0", 110), x0=80, x1=140)]))
    report(found == ["net n: klt gen-compose drew metal outside its route on 1/0"], "extra metal over a net's route names the net", "\n        ".join(found))

    found = judge(dict(drawn, paths=drawn["paths"][1:]))
    report("net n: nothing drawn on L1 at pin b.p" in found and all(m.startswith("net n:") for m in found), "a pin with nothing drawn on it names the net", "\n        ".join(found))

    # A path from one net's layer change to another net's pin joins no two terminals of one net.
    problem["nets"].append({"name": "m", "pins": [{"block": "b", "pin": "r"}]})
    stray = dict(drawn, paths=drawn["paths"] + [path("1/0", [-40, 0], [0, 80])])
    found = judge(stray, {"nets": routes["nets"] + [{"name": "m", "segments": [], "vias": []}]})
    report(
        all(f"net {name}: a drawn path from [-40, 0] to [0, 80] {off}" in found for name in ("m", "n"))
        and all(m.startswith(("net n:", "net m:")) for m in found),
        "a path between one net's layer change and another net's pin is refused, naming both",
        "\n        ".join(found),
    )

    # Directly above n's pin p on L1, m starts a separate wire on L2.
    problem, placement, routes, drawn, layers = synthetic()
    problem["blocks"][0]["pins"].extend([
        {"name": "s", "x": -100, "y": 0, "layer": "L2"},
        {"name": "t", "x": -100, "y": 80, "layer": "L2"},
    ])
    problem["nets"].append({"name": "m", "pins": [{"block": "b", "pin": p} for p in ("s", "t")]})
    routes["nets"].append({"name": "m", "segments": [
        {"layer": "L2", "x0": -100, "y0": 0, "x1": -100, "y1": 80},
    ]})
    drawn["paths"].append(path("2/0", [-100, 0], [-100, 80]))
    found = differences(problem, placement, routes, drawn, layers)
    report(
        not found,
        "pins of different nets at the same coordinates on separate layers both terminate their paths",
        "\n        ".join(found),
    )

    print(f"{passed} passed, {failures} failed")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(selftest())
