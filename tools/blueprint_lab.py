"""Capture or deploy native structure fixtures on a temporary local world."""
import argparse
from contextlib import contextmanager
import json
from pathlib import Path
from tempfile import TemporaryDirectory

import benchlock
from kubache_lab.server import server
from run_lab import load_config


@contextmanager
def instance(config, out, label, blueprints=(), *, restore=None, checkpoint=None, build="a"):
    with TemporaryDirectory(dir=out, prefix="lab-") as tmp:
        with (out / f"{label}.log").open("w", encoding="utf8", buffering=1) as log:
            game = {"a": config.a, "b": config.b}[build]
            with server(config, game, Path(tmp) / "instance", log, blueprints=blueprints,
                        restore=restore, checkpoint=checkpoint) as world:
                if restore is None:
                    world.step(400)
                yield world


def column(origin):
    x, y, z = origin
    return [(x, y+i, z) for i in range(5)]


def pair(origin):
    x, y, z = origin
    return [origin, (x+1, y, z)]


def networks(world, origins):
    result = []
    for origin in origins:
        motor, fan = world.inspect(pair(origin))
        a, b = (row["mod"]["kinetics"] for row in (motor, fan))
        if (not a["rpm"] or a["rpm"] != b["rpm"] or not a["network"]
                or a["network"] != b["network"] or a["network"]["members"] != 2):
            raise ValueError(f"broken drive: {motor}, {fan}")
        result.append(a["network"]["id"])
    if len(set(result)) != len(origins):
        raise ValueError(f"shared drive network: {result}")
    return result


def expect_rejection(world, origins, reason):
    try:
        world.deploy_blueprint("press", origins)
    except RuntimeError as exc:
        if reason in str(exc):
            return
        raise
    raise ValueError(f"accepted invalid deployment: {origins}")


def check_alpha(config, out):
    source = (95, 69, -374)
    drives = [(130, 185, z) for z in (-351, -346, -341)]
    copies = [(138, 180, -351), (138, 180, -345)]
    with instance(config, out, "capture") as world:
        original = world.inspect(column(source))
        world.capture_blueprint("press", source, (1, 5, 1), library=out)
        motor, fan = pair(drives[0])
        world.set_block(motor, "create:creative_motor[facing=east]")
        world.set_block(fan, "create:encased_fan[facing=east]")
        world.step(20)
        world.capture_blueprint("drive", motor, (2, 1, 1), library=out)
        world.deploy_blueprint("drive", drives[1:])
        world.step(20)
        ids = networks(world, drives)
        world.set_block(drives[1], "minecraft:air")
        world.step(20)
        if networks(world, drives[::2]) != ids[::2]:
            raise ValueError("breaking a copy affected the other two networks")
        if world.inspect([pair(drives[1])[1]])[0]["mod"]["kinetics"]["rpm"]:
            raise ValueError("fan without motor still running")
    # The original process and its template cache are gone. Restore from files only.
    with instance(config, out, "deploy", [out / "press.nbt", out / "drive.nbt"]) as world:
        expect_rejection(world, [copies[0], source], "occupied")
        expect_rejection(world, [copies[0], copies[0]], "overlapping")
        expect_rejection(world, [copies[0], (1000000, 180, 1000000)], "unloaded")
        if world.blocks(column(copies[0])) != ["minecraft:air"] * 5:
            raise ValueError("partial placement after preflight failure")
        placed = world.deploy_blueprint("press", copies)
        world.deploy_blueprint("drive", drives[1:])
        world.step(20)
        restored = networks(world, drives[1:])
        for origin in copies:
            rows = world.inspect(column(origin))
            for a, b in zip(original, rows):
                if (a["block"], a["inventory"]) != (b["block"], b["inventory"]):
                    raise ValueError(f"copy differs: {a}, {b}")
        world.put(copies[0], 0, "minecraft:iron_ingot", 17)
        barrels = world.inspect([source, *copies])
        inventories = [row["inventory"] for row in barrels]
        if (inventories[0] != original[0]["inventory"] or inventories[2] != inventories[0]
                or inventories[1]["stacks"] != [dict(slot=0, item="minecraft:iron_ingot", count=17)]):
            raise ValueError(f"barrels not independent: {inventories}")
        return dict(source=original, deployment=placed, barrels=barrels, networks=ids,
                    restored_networks=restored, metrics=world.metrics)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path)
    parser.add_argument("out", type=Path)
    modes = parser.add_subparsers(dest="mode", required=True)
    modes.add_parser("check-alpha")
    capture = modes.add_parser("capture")
    capture.add_argument("name")
    capture.add_argument("--origin", type=int, nargs=3, required=True)
    capture.add_argument("--size", type=int, nargs=3, required=True)
    deploy = modes.add_parser("deploy")
    deploy.add_argument("file", type=Path)
    deploy.add_argument("--at", type=int, nargs=3, action="append", required=True)
    deploy.add_argument("--ticks", type=int, default=20)
    args = parser.parse_args()
    config = load_config(args.config)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    if args.mode == "check-alpha":
        result = check_alpha(config, out)
    elif args.mode == "capture":
        with instance(config, out, "capture") as world:
            result = world.capture_blueprint(args.name, args.origin, args.size, library=out)
    else:
        with instance(config, out, "deploy", [args.file]) as world:
            result = world.deploy_blueprint(args.file.stem, args.at)
            result["mspt"] = world.step(args.ticks)
            result["origins"] = world.inspect(args.at)
            result["metrics"] = world.metrics
    (out / "result.json").write_text(json.dumps(result, indent=2), encoding="utf8")
    print(out / "result.json")


if __name__ == "__main__":
    benchlock.run_locked(main, "blueprint-lab")
