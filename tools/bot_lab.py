"""Exercise virtual player decisions on a disposable copy of the Alpha fixture."""
import argparse
import json
from pathlib import Path

import benchlock
from blueprint_lab import instance
from run_lab import load_config


def arena(world, trace):
    stone = "minecraft:stone"
    world.fill((128, 179, -352), (143, 179, -337), stone)
    for x in (128, 143):
        world.fill((x, 180, -352), (x, 183, -337), stone)
    for z in (-352, -337):
        world.fill((129, 180, z), (142, 183, z), stone)
    wall = ((134, 180, -351), (134, 183, -338))
    pig = "minecraft:pig"
    world.spawn_bot("Ada", (133.5, 180, -344.5))
    world.summon_mob(pig, (131.5, 180, -344.5), stationary=True)

    def observe(ticks):
        world.step(ticks)
        bot, = world.bots()
        trace.append(dict(tick=world.tick, **bot))
        return bot

    if observe(3)["state"] != "idle":
        raise RuntimeError("expected idle bot")
    world.order_bot("Ada", "flee", pig)
    for _ in range(12):
        bot = observe(5)
        if bot["state"] == "safe":
            break
    if bot["state"] != "safe" or bot["pos"][0] < 139.5 or bot["hits"]:
        raise RuntimeError("failed to retreat")
    target = bot["target"]
    initial_hp = bot["target_health"]
    world.fill(*wall, stone)
    world.order_bot("Ada", "hunt", pig)
    bot = observe(45)
    if (not 135 <= bot["pos"][0] < 136 or bot["hits"] or bot["state"] != "blocked"
            or bot["target"] != target or bot["target_health"] != initial_hp):
        raise RuntimeError("expected pursuit blocked by wall")
    # The direct line stays closed. Move the opening while the bot approaches it.
    first = ((134, 180, -349), (134, 183, -348))
    world.fill(*first, "minecraft:air")
    for _ in range(6):
        bot = observe(3)
        if bot["state"] == "detour" and bot["pos"][2] < -345.2:
            break
    else:
        raise RuntimeError("bot did not notice opening")
    world.fill(*first, stone)
    world.fill((134, 180, -342), (134, 183, -341), "minecraft:air")
    for _ in range(50):
        bot = observe(2)
        x, _, z = bot["pos"]
        if bot["hits"]:
            raise RuntimeError("attack before crossing the wall")
        if 134 <= x < 135 and -342 < z < -340:
            break
    else:
        raise RuntimeError("bot did not cross through the new opening")
    damaged = False
    for _ in range(60):
        bot = observe(5)
        if bot["target"] == target and bot["target_health"] is not None:
            damaged |= 0 < bot["target_health"] < initial_hp
        if bot["kills"]:
            break
    if not damaged:
        raise RuntimeError("no intermediate damage observed on original target")
    if bot["kills"] != 1 or not bot["hits"] or observe(5)["state"] != "searching":
        raise RuntimeError("failed to kill target and resume search")
    if world.remove_bot("Ada") or world.bots():
        raise RuntimeError("bot still present")

    # Running directly away would pin the player against the wall at x=138.
    world.fill(*wall, "minecraft:air")
    world.fill((138, 180, -351), (138, 183, -338), stone)
    world.spawn_bot("Bea", (133.5, 180, -344.5))
    world.summon_mob(pig, (131.5, 180, -344.5), stationary=True)
    world.order_bot("Bea", "flee", pig)
    turned = False
    for _ in range(20):
        bot = observe(5)
        turned |= bot["state"] == "detour"
        if bot["state"] == "safe":
            break
    x, _, z = bot["pos"]
    if (not turned or bot["state"] != "safe" or bot["hits"] or x >= 138
            or (x - 131.5)**2 + (z + 344.5)**2 < 64):
        raise RuntimeError("bot did not retreat along wall")
    if world.remove_bot("Bea"):
        raise RuntimeError("second bot still present")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    config = load_config(args.config)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    trace = []
    report = out / "result.json"
    try:
        with instance(config, out, "bots") as world:
            arena(world, trace)
    finally:
        report.write_text(json.dumps(trace, indent=2), encoding="utf8")
    print(report)


if __name__ == "__main__":
    benchlock.run_locked(main, "bot-lab")
