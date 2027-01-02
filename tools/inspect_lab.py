"""Inspect blocks in a temporary copy of Alpha through the native Test Lab."""
import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory

import benchlock
from kubache_lab.server import server
from kubache_lab.visual import write_report
from run_lab import load_config


def check(world):
    """Exercise inventory, kinetics and shared tank reads on alpha-live-1230."""
    barrel, motor, fan = (130, 180, -347), (130, 180, -351), (131, 180, -351)
    tank = [(137, y, -346) for y in range(73, 78)]
    remote = (1000000, 70, 1000000)
    world.set_block(barrel, "minecraft:barrel")
    world.set_block(fan, "create:encased_fan[facing=east]")
    world.set_block(motor, "create:creative_motor[facing=east]")
    empty, absent = world.inspect([barrel, remote])
    if empty["inventory"] != {"size": 27, "stacks": []} or absent["loaded"]:
        raise ValueError((empty, absent))
    world.put(barrel, 4, "minecraft:iron_ingot", 17)
    world.step(20)
    oil = (120, 75, -341)
    basin = (116, 74, -258)
    positions = [barrel, motor, fan, *tank, oil, basin, remote]
    rows = world.inspect(positions)
    if rows != world.inspect(positions):
        raise ValueError("unstable inspection at fixed tick")
    stack = dict(slot=4, item="minecraft:iron_ingot", count=17)
    if rows[0]["inventory"] != {"size": 27, "stacks": [stack]}:
        raise ValueError(rows[0])
    a, b = (row["mod"]["kinetics"] for row in rows[1:3])
    if not a["rpm"] or a["rpm"] != b["rpm"] or b["overstressed"] or "fan" not in rows[2]["mod"]:
        raise ValueError(rows[1:3])
    tanks = [row["mod"]["tank"] for row in rows[3:3+len(tank)]]
    t = tanks[0]
    if (not all(other == t for other in tanks) or t["controller"] != list(tank[0])
            or t["capacity_mb"] != 40000 or t["amount_mb"] or t["fluid"] is not None):
        raise ValueError(tanks)
    crude = rows[-3]["mod"]["tank"]
    if (crude["controller"] != [120, 73, -341] or crude["amount_mb"] != 24000
            or crude["capacity_mb"] != 24000 or crude["fluid"] != "createdieselgenerators:crude_oil"):
        raise ValueError(crude)
    water = rows[-2]["mod"]["basin"]["input"][0]
    if water != dict(fluid="minecraft:water", amount_mb=750, capacity_mb=1000):
        raise ValueError(water)
    if rows[-1]["loaded"]:
        raise ValueError("remote column loaded")
    return rows


def check_watch(world):
    source, dest = (132, 181, -347), (132, 180, -347)
    item = "minecraft:iron_ingot"
    world.set_block(dest, "minecraft:barrel")
    world.set_block(source, "minecraft:hopper[facing=down]")
    world.put(source, 0, item, 3)
    events = []

    def watch(condition, limit=100, expected=True):
        event = world.wait_until(dest, condition, ticks=limit)
        if event["matched"] != expected or event["row"] != world.inspect([dest])[0]:
            raise ValueError(event)
        events.append(event)
        return event["ticks"]

    first = watch(dict(kind="changed", path="/inventory/stacks"))
    second = watch(dict(kind="inventory", item=item, at_least=2))
    immediate = watch(dict(kind="equals", path="/inventory/stacks/0/count", value=2))
    timeout = watch(dict(kind="inventory", item=item, at_least=4), 20, False)
    if not (0 < first < 100 and 0 < second < 100 and immediate == 0 and timeout == 20):
        raise ValueError(events)
    world.step(1)
    hopper, barrel = world.inspect([source, dest])
    if (hopper["inventory"]["stacks"]
            or barrel["inventory"]["stacks"] != [dict(slot=0, item=item, count=3)]):
        raise ValueError((hopper, barrel))
    return events


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path)
    parser.add_argument("out", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--at", type=int, nargs=3, action="append", metavar=("X", "Y", "Z"))
    mode.add_argument("--check-alpha", action="store_true")
    parser.add_argument("--ticks", type=int, default=400)
    parser.add_argument("--until", type=json.loads, help="watch condition JSON for one --at")
    parser.add_argument("--budget", type=int, default=200)
    args = parser.parse_args()
    if args.until is not None and (not args.at or len(args.at) != 1 or not isinstance(args.until, dict)):
        parser.error("--until requires one --at and a condition object")
    if args.ticks < 1:
        parser.error("expected positive warmup ticks")
    cfg = load_config(args.config)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    with TemporaryDirectory(dir=out, prefix="lab-") as tmp:
        with (out / "server.log").open("w", encoding="utf8", buffering=1) as log:
            with server(cfg, cfg.a, Path(tmp) / "instance", log) as world:
                world.step(args.ticks)
                watch = None
                if args.check_alpha:
                    watch = check_watch(world)
                    rows = check(world)
                elif args.until is not None:
                    watch = world.wait_until(args.at[0], args.until, ticks=args.budget)
                    rows = [watch["row"]]
                else:
                    rows = world.inspect(args.at)
                result = dict(tick=world.tick, metrics=world.metrics, blocks=rows)
                if watch is not None:
                    result["watch"] = watch
    write_report(out / "inspect.json", result)
    print(f"{len(rows)} positions at tick {world.tick}: {out / 'inspect.json'}")
    if args.until is not None and not watch["matched"]:
        raise SystemExit("condition not reached within tick budget")


if __name__ == "__main__":
    benchlock.run_locked(main, "inspect-lab")
