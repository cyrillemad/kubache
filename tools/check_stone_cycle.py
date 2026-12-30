#!/usr/bin/env python3
"""Material balance for the Alpha quarry fixture. No ticks, fuel estimates or RNG draws."""
import argparse
import json
from collections import Counter
from pathlib import Path

CREATE = Path(__file__).resolve().parents[1] / "mods/create-sunrise/create/data/create/recipe"


def check(resources, flint, clay, washed, *, batches=1, keep_crusher_clay=False):
    if batches < 1:
        raise ValueError("need at least one batch")
    vanilla = resources / "data/minecraft/recipe"
    stock = Counter(cobblestone=64 * batches)

    def recipe(root, name):
        return json.loads((root / (name + ".json")).read_text(encoding="utf8"))

    def consume(key, n):
        if n < 0 or stock[key] < n:
            raise ValueError(f"{key}: need {n}, have {stock[key]}")
        stock[key] -= n

    def item(key):
        if not key.startswith("minecraft:"):
            raise ValueError(key)
        return key.split(":")[1]

    def process(name, runs, rolls=None):
        data = recipe(CREATE, name)
        if data["type"] != "create:" + name.split("/")[0]:
            raise ValueError(name)
        for part in data["ingredients"]:
            if isinstance(part, dict):
                consume(item(part["fluid"]), runs * part["amount"])
            else:
                consume("cobblestone" if part == "#c:cobblestones" else item(part), runs)
        rolls = dict(rolls or {})
        for out in data["results"]:
            key = item(out["id"])
            hits = runs
            if "chance" in out:
                probability, hits = rolls.pop(key)
                if probability != out["chance"] or not 0 <= hits <= runs:
                    raise ValueError(f"{name}: invalid roll count or chance for {key}")
            stock[key] += hits * out.get("amount", out.get("count", 1))
        if rolls:
            raise ValueError(rolls)

    def finish(name, runs):
        data = recipe(vanilla, name)
        if data["type"] == "minecraft:smelting":
            consume(item(data["ingredient"]), runs)
        elif data["type"] == "minecraft:crafting_shaped" and data["pattern"] == ["##", "##"]:
            consume(item(data["key"]["#"]), runs * 4)
        else:
            raise ValueError(name)
        stock[item(data["result"]["id"])] += runs * data["result"].get("count", 1)

    finish("stone", 16 * batches)
    finish("stone_bricks", 2 * batches)
    process("mixing/lava_from_cobble", 8 * batches)
    process("milling/cobblestone", 40 * batches)
    process("milling/gravel", 8 * batches)
    process("compacting/andesite_from_flint", 4 * batches)
    process("crushing/gravel", 20 * batches, {"flint": (0.1, flint), "clay_ball": (0.05, clay)})
    process("splashing/sand", 16 * batches, {"clay_ball": (0.25, washed)})
    fired = washed if keep_crusher_clay else clay + washed
    finish("brick", fired)
    finish("bricks", fired // 4)
    expected = Counter(stone=8 * batches, stone_bricks=8 * batches, andesite=4 * batches,
                       gravel=8 * batches, sand=4 * batches, bricks=fired // 4,
                       brick=fired % 4, flint=flint)
    if keep_crusher_clay:
        expected["clay_ball"] = clay
    if stock != expected:
        raise ValueError(f"unexpected balance {stock} vs {expected}")
    return dict(expected)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--resources", type=Path, required=True)
    parser.add_argument("--hits", type=int, nargs=3, metavar=("FLINT", "CLAY", "WASHED_CLAY"))
    parser.add_argument("--batches", type=int, default=1, help="number of 64-cobblestone batches")
    parser.add_argument("--keep-crusher-clay", action="store_true",
                        help="fire only washed clay, leaving both crushers' byproducts in storage")
    args = parser.parse_args()
    for hits in ([args.hits] if args.hits else [(0, 0, 0), (2, 1, 4), (20, 20, 16)]):
        print(hits, check(args.resources, *hits, batches=args.batches,
                          keep_crusher_clay=args.keep_crusher_clay))
