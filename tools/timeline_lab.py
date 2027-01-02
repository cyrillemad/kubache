"""Record tick-by-tick changes and check invariants on a disposable Alpha copy."""
import argparse
import json
from pathlib import Path

import benchlock
from blueprint_lab import instance
from kubache_lab.visual import write_report
from run_lab import load_config


def check_alpha(world):
    source, dest = [132, 181, -347], [132, 180, -347]
    positions = [source, dest]
    item = "minecraft:iron_ingot"
    world.set_block(dest, "minecraft:barrel")
    world.set_block(source, "minecraft:hopper[facing=down]")
    world.put(source, 0, item, 3)
    total = dict(kind="item_total", positions=positions, item=item, count=3)
    empty = dict(kind="equals", pos=dest, path="/inventory/stacks", value=[])
    initial = world.timeline(positions, ticks=20, assertions=[dict(total, count=4)])
    failure = initial["timeline"]["failure"]
    if initial["ticks"] != 0 or not failure or failure["actual"] != 3:
        raise RuntimeError(initial)

    # Intentionally invalid after the first transfer, to test the exact stop tick.
    start = world.tick
    first = world.timeline(positions, ticks=20, assertions=[total, empty])
    failure = first["timeline"]["failure"]
    if (first["ticks"] != 1 or not failure or failure["assertion"] != 1
            or failure["actual"] != [dict(slot=0, item=item, count=1)]
            or world.inspect(positions) != first["timeline"]["events"][-1]["rows"]):
        raise RuntimeError(first)

    rest = world.timeline(positions, ticks=20, assertions=[total])
    events = rest["timeline"]["events"]
    if rest["timeline"]["failure"] or [e["tick"] - start for e in events] != [1, 9, 17]:
        raise RuntimeError(rest)
    for count, event in enumerate(events, 1):
        amounts = [sum(s["count"] for s in row["inventory"]["stacks"]) for row in event["rows"]]
        if amounts != [3 - count, count]:
            raise RuntimeError(event)
    if events[-1]["rows"] != world.inspect(positions):
        raise RuntimeError("last recorded inventories differ from live state")
    world.step(1)
    return dict(initial_failure=initial, first_transfer=first, resumed=rest)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path)
    parser.add_argument("out", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--spec", type=Path)
    mode.add_argument("--check-alpha", action="store_true")
    parser.add_argument("--restore", type=Path)
    parser.add_argument("--checkpoint", type=Path)
    parser.add_argument("--build", choices=["a", "b"], default="a")
    args = parser.parse_args()
    if args.check_alpha and args.restore:
        parser.error("--check-alpha requires a fresh fixture")
    config = load_config(args.config, restoring=args.restore is not None)
    spec = json.loads(args.spec.read_text(encoding="utf-8-sig")) if args.spec else None
    out = args.out.resolve()
    if args.restore and (out.is_relative_to(args.restore.resolve())
                         or (args.checkpoint and args.checkpoint.resolve().is_relative_to(args.restore.resolve()))):
        parser.error("output and new checkpoint must be outside the restored snapshot")
    out.mkdir(parents=True, exist_ok=False)
    with instance(config, out, "timeline", restore=args.restore, checkpoint=args.checkpoint,
                  build=args.build) as world:
        if args.check_alpha:
            result = check_alpha(world)
            failure = None
        else:
            result = world.timeline(**spec)
            result["spec"] = spec
            failure = result["timeline"]["failure"]
    report = out / "timeline.json"
    write_report(report, result)
    print(report)
    if failure is not None:
        raise SystemExit(f"Timeline stopped at tick {failure['tick']}: {failure}")


if __name__ == "__main__":
    benchlock.run_locked(main, "timeline-lab")
