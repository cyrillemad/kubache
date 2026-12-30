#!/usr/bin/env python3
"""Check the final English console output of stone_cycle/10..12 against the recipes."""
import argparse
import re
from collections import Counter, defaultdict
from pathlib import Path

from check_stone_cycle import check

# This is a fixture-specific reader of the server's "data get block" output.
# Only slots count as stock. In particular, a chute's Filter is not an item.
DATA = re.compile(r"(-?\d+), (-?\d+), (-?\d+) has the following block data: (.+)")
STACK = re.compile(r'\{count: (\d+), Slot: \d+b, id: "minecraft:(\w+)"\}')
OUTPUTS = {
    (695, 105): "stone", (702, 105): "stone_bricks", (698, 113): "gravel",
    (705, 112): "sand", (726, 112): "andesite", (714, 105): "bricks",
    (713, 105): "brick",
}


def verify_route(text):
    _, started, run = text.rpartition("train 1 to Terminal and back to Quarry: true")
    if not started:
        raise ValueError("no shuttle departure")
    # Check the two stopped readings during loading, return to the other stop
    # and transition back to entry zero. Fuel consumed in transit is separate.
    rows = re.findall(r"train 1 speed .*?gasoline:(\d+),.*? at ([\d.-]+) .*? schedule (\d) (\w+)", run)
    loading = [int(n) for n, x, step, phase in rows
               if (x, step, phase) == ("164.5", "0", "PostTransit")]
    if len(loading) < 2 or loading[1] <= loading[0]:
        raise ValueError("no measured loading at Terminal")
    for index, (_, x, step, phase) in enumerate(rows):
        if (x, step, phase) == ("693.5", "1", "PostTransit"):
            if any(s == "0" and p == "InTransit" for _, _, s, p in rows[index + 1:]):
                break
    else:
        raise ValueError("missing return or second departure")
    receiver = [int(n) for n in re.findall(
        r'688, 64, -2314 has the following block data: .*?gasoline".*?Amount: (\d+)', run)]
    if not any(b > a for a, b in zip(receiver, receiver[1:])):
        raise ValueError("no increase in receiver stock")
    for y, product in ((72, "diesel"), (73, "gasoline")):
        if not re.search(rf'130, {y}, -189 has the following block data: .*?:{product}".*?Amount: [1-9]', run):
            raise ValueError(f"no {product} observed in the tower")


def verify(text, resources, *, resumed=None):
    verify_route(text)
    if resumed is not None:
        # The optional log must be from the same saved workshop, after the trip.
        text = resumed
    # Keep readings from one frozen checkpoint. Never fill holes with older values.
    _, marker, tail = text.rpartition("Sprint completed")
    final, ledger, rest = tail.partition("ledger: checks")
    if not marker or not ledger or not re.match(r" \d+, mismatches 0,", rest):
        raise ValueError("missing final checkpoint or nonzero ledger mismatches")
    blocks = defaultdict(list)
    for x, y, z, data in DATA.findall(final):
        blocks[int(x), int(y), int(z)].append(data)

    def read(x, y, z=-2308, index=0):
        rows = blocks[x, y, z]
        if not -len(rows) <= index < len(rows):
            raise ValueError(f"missing reading for {(x, y, z)}")
        return rows[index]

    def slots(*pos):
        row = read(*pos)
        found = STACK.findall(row)
        if row.count("Slot:") != len(found):
            raise ValueError(f"unexpected item format at {pos}: {row}")
        stock = Counter()
        for count, item in found:
            stock[item] += int(count)
        return stock

    actual = Counter()
    for pos, item in OUTPUTS.items():
        stock = slots(*pos)
        if set(stock) - {item}:
            raise ValueError(f"unexpected product at {pos}: {stock}")
        actual.update(stock)
    for x in (705, 713):
        byproducts = slots(x, 114)
        if set(byproducts) - {"clay_ball", "flint"}:
            raise ValueError(f"crusher still holds products: {byproducts}")
        actual.update(byproducts)

    for pos in [(695, 109), (701, 109), (698, 117), (705, 122), (713, 122),
                (718, 124), (730, 126), (723, 116), (713, 110, -2309), (713, 110),
                (713, 112), (713, 112, -2309), (713, 111, -2309), (713, 108),
                (713, 106), (701, 105), (730, 121), (724, 114), (726, 114)]:
        if slots(*pos):
            raise ValueError(f"unfinished queue at {pos}")
    for x in (695, 701, 713):
        if set(slots(x, 107)) - {"coal"}:
            raise ValueError(f"unfinished furnace at {x}")
    for x in (724, 726):
        if "BasinTanks" in read(x, 114):
            raise ValueError(f"fluid left in basin at {x}")

    # Only washed clay reaches the furnace. Its independent recipe counter
    # must agree with all finished blocks and the crafter's partial group.
    # An instrumented replay may also print the full furnace before the
    # regular final snapshot. RecipesUsed is the last reading before ledger.
    recipes = read(713, 107, index=-1)
    fired = re.fullmatch(r'\{"minecraft:brick": (\d+)\}', recipes)
    if not fired and recipes != "{}":
        raise ValueError(f"unexpected furnace recipes: {recipes}")
    hits = (actual["flint"], actual["clay_ball"], int(fired[1]) if fired else 0)
    expected = check(resources, *hits, batches=2, keep_crusher_clay=True)
    if actual != Counter(expected):
        raise ValueError(f"recipe mismatch: {actual} vs {expected}")
    return expected


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--resources", type=Path, required=True)
    parser.add_argument("--resumed", type=Path, help="final readings after restarting the same save")
    args = parser.parse_args()
    resumed = args.resumed.read_text(encoding="utf8") if args.resumed else None
    print(verify(args.log.read_text(encoding="utf8"), args.resources, resumed=resumed))
