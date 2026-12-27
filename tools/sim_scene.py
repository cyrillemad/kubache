#!/usr/bin/env python3
"""SIM-S0 scenes: the megafactory (the owner's reference scene, 15.12.2026) and a large railway.

Megafactory, one copy:
  * 32 cells, each its own kinetic network turned by one large water wheel (real water: a trough of
    flowing water under the wheel), sped up 2x by a large cog -> cog pair to 8 RPM;
  * every cell: 3 presses over 3 belts (chest -> hopper -> belt -> press -> hopper -> chest), a pair of
    crushing wheels fed iron ore from a chest (output into a chest), a millstone fed wheat (no output
    extraction: it fills and stops), a drill off a gearbox, and a bank of cogwheels; ~38 cogwheels a cell;
  * even cells: a mixer over a basin fed andesite and iron nuggets (it keeps its alloy). A mixer works only
    at medium speed (30 RPM), so a large cog -> cog -> large cog -> mixer chain takes it to 32 RPM, which
    costs 128 SU of the wheel's 512: an even cell has no saw and no fan (384 + 128 = 512 SU);
  * odd cells: two saws and two fans instead (384 + 128 = 512 SU);
  * per copy: 32 water wheels, 96 belts, ~1200 cogwheels, 304 machines (96 presses, 64 crushing wheels,
    16 mixers, 32 millstones, 32 drills, 32 saws, 32 fans);
  * idle like in life: per cell variant some machines have no input (empty chest, drill in air, saws
    always), some a full output (press line 3's output chest is full of sheets, so its belt backs up),
    millstones fill their own output and stop.

`cells(origin)` gives the cells of a copy, `cell_blocks` / `cell_belts` one cell. Copies stand `SPACING`
blocks apart along x so that bots standing at different copies do not share chunks (view distance 10).

The geometry was checked in the game (docs/create-port/sim-s0-baseline.md, "Scene"): belts carry from the
input chest to the output chest, the crushing controller sinks items, the wheels are not overstressed.
"""
from dataclasses import dataclass

# --- megafactory ------------------------------------------------------------------------------------------

# Where copy 0 stands: far from spawn (no village / spawn chunks), above the terrain of seed 1234.
ORIGIN_X, ORIGIN_Z = 4000, 4000
BASE_Y = 200
SPACING = 1024           # blocks between copies along x (> 2 x view distance 10 x 16 + the copy's size)
COLS, ROWS = 4, 8        # cells of a copy: COLS along x, ROWS along z
CELL_DX, CELL_DZ = 36, 11
CELLS = COLS * ROWS

IRON = "minecraft:iron_ingot"
SHEET = "create:iron_sheet"
ORE = "minecraft:iron_ore"
ANDESITE = "minecraft:andesite"
NUGGET = "minecraft:iron_nugget"
WHEAT = "minecraft:wheat"


def chest(item=None, slots=27, facing="north"):
    """A chest, full of `item` (64 a slot) or empty."""
    if not item:
        return f"minecraft:chest[facing={facing}]"
    items = ",".join(f'{{Slot:{i}b,id:"{item}",count:64}}' for i in range(slots))
    return f"minecraft:chest[facing={facing}]{{Items:[{items}]}}"


@dataclass(frozen=True)
class Cell:
    x: int        # the water wheel's x
    y: int        # the water wheel's y
    z: int        # the water wheel's z
    index: int    # 0..CELLS-1 within its copy (picks the idle variant)

    @property
    def bus(self):
        """(H, C): height and z of the main drive line (along +x), one up and one south of the wheel."""
        return self.y + 1, self.z + 1


def copy_origin(copy):
    return ORIGIN_X + copy * SPACING, ORIGIN_Z


def cells(copy):
    ox, oz = copy_origin(copy)
    out = []
    for c in range(COLS):
        for r in range(ROWS):
            out.append(Cell(ox + c * CELL_DX, BASE_Y, oz + r * CELL_DZ, c * ROWS + r))
    return out


def copy_box(copy):
    """(x0, y0, z0, x1, y1, z1) holding every block of a copy, with a block of margin."""
    ox, oz = copy_origin(copy)
    return (ox - 3, BASE_Y - 6, oz - 6,
            ox + (COLS - 1) * CELL_DX + 33, BASE_Y + 6, oz + (ROWS - 1) * CELL_DZ + 6)


def copy_centre(copy):
    x0, _, z0, x1, _, z1 = copy_box(copy)
    return (x0 + x1) // 2, (z0 + z1) // 2


# Offsets along the bus (x relative to the wheel): presses at PRESS, the crusher's two gearboxes and the
# gearshift between them, the gearbox under the millstone and over the mixer, the gearbox of the drill and
# saw, the gearbox of the fan, then the cog bank.
PRESS = (3, 6, 9)
LINK = 4                 # the cog where the upper line hands rotation down to the belts' line
CRUSH = 11               # gearbox, gearshift (unpowered: a shaft), gearbox at CRUSH, CRUSH+1, CRUSH+2
MILL = 15                # gearbox[axis=z]: millstone above; in even cells the mixer chain below, the mixer at
                         # (MILL+2, H-2, C+2) over its basin at H-4
DRILL = 17               # gearbox[axis=y]: drill north (odd cells: saw south)
SAWFAN = 18              # odd cells, gearbox[axis=y]: fan north, saw south
FAN = 19                 # odd cells, gearbox[axis=y]: fan north
BANK = (20, 32)          # cogwheels at x in [20, 32) on the bus line and on the line south of it

# Which side the crushing wheels go (+1 south of the bus, -1 north) and which way the belts carry
# (+1 toward +z): fixed by the wheels' turn, which the trough's flow decides (checked in the game: on the
# south side the pair turns outward and throws the ore out; a powered gearshift makes both turn alike).
CRUSH_SIDE = -1
BELT_DIR = -1


def has_mixer(i):
    """Even cells have the mixer, odd cells the saws and fans (the stress budget, see the top)."""
    return i % 2 == 0


def variant(i):
    """What works in cell i: a third of the presses stand with no input or a full output, every other
    mixer and drill has nothing to do, a quarter of the millstones are empty."""
    return {
        "press2_input": i % 2 == 0,          # press line 2: ingots, else an empty input chest
        "mixer_input": i % 4 == 0,           # of the even cells' mixers, every other one
        "drill_block": i % 4 in (0, 1),      # obsidian in front (works for ever), else air
        "mill_input": i % 4 != 3,
    }


def cell_blocks(cell):
    """(x, y, z, block) of a cell in placing order, its belts aside (`cell_belts`). The belt shafts are in
    the list: the belt connector joins them."""
    X, Y, Z = cell.x, cell.y, cell.z
    H, C = cell.bus
    v = variant(cell.index)
    b = []
    # Trough of flowing water under the wheel, along z: stone floor and walls, a source at the north end.
    for dz in range(-4, 5):
        for dx in (-1, 0, 1):
            b.append((X + dx, Y - 3, Z + dz, "minecraft:stone"))
        b.append((X - 1, Y - 2, Z + dz, "minecraft:stone"))
        b.append((X + 1, Y - 2, Z + dz, "minecraft:stone"))
    b.append((X, Y - 2, Z - 4, "minecraft:stone"))
    b.append((X, Y - 2, Z + 4, "minecraft:stone"))
    b.append((X, Y, Z, "create:large_water_wheel[axis=x,extension=false]"))
    b.append((X, Y - 2, Z - 3, "minecraft:water"))
    # 4 RPM -> 8 RPM: the large cog on the wheel's axle, the small cog diagonally above and south of it.
    b.append((X + 1, Y, Z, "create:large_cogwheel[axis=x]"))
    b.append((X + 1, H, C, "create:cogwheel[axis=x]"))
    # The upper line along +x at (H, C).
    line = {}
    for dx in range(2, BANK[0]):
        line[dx] = "create:cogwheel[axis=x]"
    for dx in PRESS:
        line[dx] = "create:mechanical_press[facing=east]"
    line[CRUSH] = "create:gearbox[axis=y]"
    line[CRUSH + 1] = "create:gearshift[axis=x,powered=false]"
    line[CRUSH + 2] = "create:gearbox[axis=y]"
    line[MILL] = "create:gearbox[axis=z]"
    line[DRILL] = "create:gearbox[axis=y]"
    if not has_mixer(cell.index):
        line[SAWFAN] = "create:gearbox[axis=y]"
        line[FAN] = "create:gearbox[axis=y]"
    for dx in range(BANK[0], BANK[1]):
        line[dx] = "create:cogwheel[axis=x]"
    for dx in sorted(line):
        b.append((X + dx, H, C, line[dx]))
    # The bank's second line, meshing with the first.
    for dx in range(BANK[0], BANK[1]):
        b.append((X + dx, H, C + 1, "create:cogwheel[axis=x]"))
    # Down to the belts' line (H-2, C-1): two cogs, each meshing with the one before.
    b.append((X + LINK, H - 1, C, "create:cogwheel[axis=x]"))
    b.append((X + LINK, H - 1, C - 1, "create:cogwheel[axis=x]"))
    b.append((X + LINK, H - 2, C - 1, "create:cogwheel[axis=x]"))
    lo, hi = min(PRESS), max(PRESS)
    for dx in range(lo, hi + 1):
        if dx != LINK:
            b.append((X + dx, H - 2, C - 1, "create:shaft[axis=x]"))
    # Belt end shafts (the belt connector joins them to the starts on the belts' line).
    for dx in PRESS:
        b.append((X + dx, H - 2, C + 1, "create:shaft[axis=x]"))
    # Even cells: the mixer's drive, 8 -> 16 -> 32 RPM. A large cog under the millstone's gearbox, a cog
    # diagonally south-east of it, a large cog on that cog's axle one lower; the mixer (a cog) meshes with
    # it diagonally (`cell_machines`).
    if has_mixer(cell.index):
        b.append((X + MILL, H - 1, C, "create:large_cogwheel[axis=y]"))
        b.append((X + MILL + 1, H - 1, C + 1, "create:cogwheel[axis=y]"))
        b.append((X + MILL + 1, H - 2, C + 1, "create:large_cogwheel[axis=y]"))
    return b


def cell_belts(cell):
    """The belts as (x, y, z_from, z_to): shaft to shaft, clicked in this order."""
    H, C = cell.bus
    return [(cell.x + dx, H - 2, C - 1, C + 1) for dx in PRESS]


def cell_machines(cell):
    """(x, y, z, block) placed after the belts: chests, hoppers, machines on the side outputs."""
    X = cell.x
    H, C = cell.bus
    v = variant(cell.index)
    b = []
    # Press lines: input chest + hopper over the belt's first block, hopper + chest after its last.
    for n, dx in enumerate(PRESS):
        x = X + dx
        src, dst = (C - 1, C + 2) if BELT_DIR > 0 else (C + 1, C - 2)
        face_out = "south" if BELT_DIR > 0 else "north"
        if n == 0:
            feed, out = chest(IRON), chest()
        elif n == 1:
            feed, out = (chest(IRON) if v["press2_input"] else chest()), chest()
        else:
            feed, out = chest(IRON), chest(SHEET)        # full output: the belt backs up
        b.append((x, H, src, feed))
        b.append((x, H - 1, src, "minecraft:hopper[facing=down]"))
        b.append((x, H - 2, dst, f"minecraft:hopper[facing={face_out}]"))
        b.append((x, H - 2, dst + BELT_DIR, out))
    # Crushing wheels on CRUSH_SIDE of the gearboxes, ore from a chest above, a chest below.
    s = CRUSH_SIDE
    xa, xm, xb = X + CRUSH, X + CRUSH + 1, X + CRUSH + 2
    b.append((xa, H, C + s, "create:crushing_wheel[axis=z]"))
    b.append((xb, H, C + s, "create:crushing_wheel[axis=z]"))
    b.append((xm, H + 2, C + s, chest(ORE)))
    b.append((xm, H + 1, C + s, "minecraft:hopper[facing=down]"))
    b.append((xm, H - 1, C + s, "minecraft:hopper[facing=down]"))
    b.append((xm, H - 2, C + s, chest()))
    # Millstone over the gearbox (fed wheat, nothing takes its output).
    x = X + MILL
    b.append((x, H + 1, C, "create:millstone"))
    b.append((x, H + 3, C, chest(WHEAT) if v["mill_input"] else chest()))
    b.append((x, H + 2, C, "minecraft:hopper[facing=down]"))
    saw = "create:mechanical_saw[facing=south,axis_along_first=false,flipped=false]"
    if has_mixer(cell.index):
        # The mixer at the end of its chain, over its basin, which is fed andesite and nuggets from both
        # sides and keeps its alloy (no hopper under it: one would drain the ingredients too).
        xm, zm = X + MILL + 2, C + 2
        b.append((xm, H - 2, zm, "create:mechanical_mixer"))
        b.append((xm, H - 4, zm, "create:basin"))
        b.append((xm, H - 3, zm - 1, chest(ANDESITE) if v["mixer_input"] else chest()))
        b.append((xm, H - 4, zm - 1, "minecraft:hopper[facing=south]"))
        b.append((xm, H - 3, zm + 1, chest(NUGGET) if v["mixer_input"] else chest()))
        b.append((xm, H - 4, zm + 1, "minecraft:hopper[facing=north]"))
    else:
        # Saws south of the drill's gearbox and the next one, fans north of the next two.
        b.append((X + DRILL, H, C + 1, saw))
        b.append((X + SAWFAN, H, C + 1, saw))
        b.append((X + SAWFAN, H, C - 1, "create:encased_fan[facing=north]"))
        b.append((X + FAN, H, C - 1, "create:encased_fan[facing=north]"))
    # Drill north of its gearbox (obsidian in front, or air).
    x = X + DRILL
    b.append((x, H, C - 1, "create:mechanical_drill[facing=north]"))
    if v["drill_block"]:
        b.append((x, H, C - 2, "minecraft:obsidian"))
    return b


def census():
    """What one copy holds, counted from the lists above (the game's own count goes in the report)."""
    from collections import Counter
    n = Counter()
    for cell in cells(0):
        for *_, blk in cell_blocks(cell) + cell_machines(cell):
            n[blk.split("[")[0].split("{")[0]] += 1
        n["belt (3 long)"] += len(cell_belts(cell))
    return dict(sorted(n.items()))


if __name__ == "__main__":
    import json
    print(json.dumps({"box_copy0": copy_box(0), "centre_copy0": copy_centre(0), "census": census()}, indent=1))
