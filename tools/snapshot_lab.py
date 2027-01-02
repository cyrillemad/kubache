"""Check hopper cooldown and item conservation across two cold restores."""
import argparse
import json
from pathlib import Path

import benchlock
from blueprint_lab import instance
from run_lab import load_config


def check(config, out):
    checkpoint = out / "checkpoint"
    hopper, barrel = [132, 181, -347], [132, 180, -347]
    positions = [hopper, barrel]
    item = "minecraft:iron_ingot"
    rule = dict(kind="item_total", positions=positions, item=item, count=3)
    spec = dict(positions=positions, ticks=20, assertions=[rule])
    (out / "spec.json").write_text(json.dumps(spec, indent=2), encoding="utf8")

    def setup(world):
        world.set_block(barrel, "minecraft:barrel")
        world.set_block(hopper, "minecraft:hopper[facing=down]")
        world.put(hopper, 0, item, 3)
        world.step(4)
        return world.tick, world.inspect(positions)

    with instance(config, out, "capture", checkpoint=checkpoint) as world:
        start, rows = setup(world)

    timing = {}

    def transfers(world, label):
        timing[label] = [world.timing(hopper)]
        if world.tick != start or world.inspect(positions) != rows:
            raise RuntimeError(f"{label}: inventory differs from checkpoint")
        first = world.timeline(**dict(spec, ticks=1))
        if first["timeline"]["failure"] or len(first["timeline"]["events"]) != 1:
            raise RuntimeError(f"{label}: unexpected inventory change in first tick")
        timing[label].append(world.timing(hopper))
        result = world.timeline(**dict(spec, ticks=spec["ticks"] - 1))
        result["first_step"] = first
        (out / f"{label}.json").write_text(json.dumps(result, indent=2), encoding="utf8")
        events = result["timeline"]["events"]
        if result["timeline"]["failure"] or events[0]["rows"] != rows:
            raise RuntimeError(f"{label}: inventory differs from checkpoint")
        if len(events) != 3:
            raise RuntimeError(f"{label}: expected two transfers")
        for count, event in enumerate(events, 1):
            actual = [sum(s["count"] for s in row["inventory"]["stacks"]) for row in event["rows"]]
            if actual != [3-count, count]:
                raise RuntimeError(f"{label}: wrong inventory totals {actual}")
        return events

    with instance(config, out, "control") as world:
        if setup(world) != (start, rows):
            raise RuntimeError("control fixture differs from checkpoint")
        control = transfers(world, "control")

    runs = []
    for label in ("first", "second"):
        with instance(config, out, label, restore=checkpoint) as world:
            runs.append(transfers(world, label))
    if runs[0] != runs[1]:
        raise RuntimeError("restored timelines differ")
    if [e["rows"] for e in control] != [e["rows"] for e in runs[0]]:
        raise RuntimeError("inventory transitions differ from control")
    if timing["first"] != timing["second"]:
        raise RuntimeError("chunk activation or cooldown differs across restores")
    before, after = timing["first"]
    if not (before["loaded"] and after["block_ticking"] and before["hopper_cooldown"] == 5):
        raise RuntimeError(f"unexpected chunk or hopper state: {timing}")
    activation_delay = int(not before["block_ticking"] and after["hopper_cooldown"] == 5)
    baseline = [e["tick"] - start for e in control[1:]]
    restored = [e["tick"] - start for e in runs[0][1:]]
    active = [offset - activation_delay for offset in restored]
    return dict(tick=start, restores_identical=True, continuous_match=control == runs[0],
                control=baseline, restored=restored, activation_delay=activation_delay,
                active_ticks=active, active_match=active == baseline, timing=timing)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--strict", action="store_true", help="require continuous-run timing")
    args = parser.parse_args()
    config = load_config(args.config)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    report = out / "result.json"
    result = check(config, out)
    report.write_text(json.dumps(result, indent=2), encoding="utf8")
    print(report)
    if result["control"] != [5, 13]:
        raise SystemExit("unexpected control timing")
    if not result["active_match"]:
        raise SystemExit("unexpected transfer timing after chunk activation")
    if not result["continuous_match"]:
        print(f"Restart timing differs: {result['control']} -> {result['restored']}")
        if args.strict:
            raise SystemExit("restart differs from continuous run")


if __name__ == "__main__":
    benchlock.run_locked(main, "snapshot-lab")
