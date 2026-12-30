#!/usr/bin/env python3
"""Material balance for the Alpha quarry fixture. No ticks, fuel estimates or RNG draws."""
import argparse
import json
from collections import Counter
from pathlib import Path

CREATE = Path(__file__).resolve().parents[1] / "mods/create-sunrise/create/data/create/recipe"


def check(resources, flint, clay, washed):
    vanilla = resources / "data/minecraft/recipe"
    stock = Counter(cobblestone=64)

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

    finish("stone", 16)
    finish("stone_bricks", 2)
    process("mixing/lava_from_cobble", 8)
    process("milling/cobblestone", 40)
    process("milling/gravel", 8)
    process("compacting/andesite_from_flint", 4)
    process("crushing/gravel", 20, {"flint": (0.1, flint), "clay_ball": (0.05, clay)})
    process("splashing/sand", 16, {"clay_ball": (0.25, washed)})
    finish("brick", clay + washed)
    finish("bricks", (clay + washed) // 4)
    expected = Counter(stone=8, stone_bricks=8, andesite=4, gravel=8, sand=4,
                       bricks=(clay + washed) // 4, brick=(clay + washed) % 4, flint=flint)
    if stock != expected:
        raise ValueError(f"unexpected balance {stock} vs {expected}")
    return dict(expected)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--resources", type=Path, required=True)
    parser.add_argument("--hits", type=int, nargs=3, metavar=("FLINT", "CLAY", "WASHED_CLAY"))
    args = parser.parse_args()
    for hits in ([args.hits] if args.hits else [(0, 0, 0), (2, 1, 4), (20, 20, 16)]):
        print(hits, check(args.resources, *hits))
