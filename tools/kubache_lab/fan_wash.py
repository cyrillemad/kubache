"""Alpha fixture. These cells occupy the upper part of overworld chunk (8, -22)."""
from collections import Counter
from math import floor

CELLS = [(131, 180 + 3*i, -351 + 2*j) for i in range(16) for j in range(8)]


def run(world, windows):
    phases = {"alpha": world.sample(400, windows)}
    world.fill((132, 179, -352), (134, 226, -336), "minecraft:glass")
    for x, y, z in CELLS:
        world.set_block((x+2, y, z), "minecraft:air")
        world.set_block((x+1, y, z), "minecraft:water")
        world.set_block((x, y, z), "create:encased_fan[facing=east]")
        world.set_block((x-1, y, z), "create:creative_motor[facing=east]")
    phases["empty"] = world.sample(400, windows)
    for x, y, z in CELLS:
        # The original Alpha fixture formatted y + 0.25 with "%.1f".
        pos = (x+2.5, y+0.2, z+0.5)
        world.drop(pos, "minecraft:gravel", 16)
        if y % 2:
            world.drop(pos, "minecraft:sand", 16)
    phases["washed"] = world.sample(400, windows)
    return phases


def inspect_live(world):
    blocks = world.blocks(CELLS)
    if blocks != ["create:encased_fan"] * len(CELLS):
        raise ValueError(f"unexpected live rig: {Counter(blocks)}")
    items = world.items((128, 176, -352), (144, 320, -336))
    rows = sorted((*d["pos"], d["item"], d["count"], d["age"]) for d in items)
    verify(rows)
    return rows


def verify(items):
    expected = {(x+2, y, z) for x, y, z in CELLS}
    actual = set()
    counts = Counter()
    for x, y, z, name, count, age in items:
        cell = (floor(x), floor(y), floor(z))
        actual.add(cell)
        if name not in {"minecraft:flint", "minecraft:iron_nugget", "minecraft:clay_ball"}:
            raise ValueError(f"unexpected output {name} at {cell}")
        if not 1 <= count <= 64 or age < 0:
            raise ValueError(f"invalid stack at {cell}")
        counts[name] += count
    if actual != expected:
        raise ValueError(f"wrong cells: missing={sorted(expected-actual)[:5]}, "
                         f"extra={sorted(actual-expected)[:5]}")
    return dict(cells=len(actual), stacks=len(items), totals=dict(counts))
