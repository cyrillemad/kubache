#!/usr/bin/env python3
"""Which blocks of the factory scene cost the frame: build a k x k x k factory (bench_gears.py's
`--scene factory`), then take one kind of block away at a time and bench after each step.

The drop of the frame's prepare time between two steps, over the block entities that left with
it, is what one block entity of that kind costs per frame.

    python tools/bench_factory_ablate.py --ctl core/target/release/sunrise-ctl.exe --side 5
"""
import argparse
import datetime as dt
import json
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench_gears as bg  # noqa: E402

# Cumulative: every step removes its blocks on top of the steps before it.
STEPS = [
    ("belts", ["create:belt"]),
    ("press+mixer", ["create:mechanical_press", "create:mechanical_mixer"]),
    ("drill+saw", ["create:mechanical_drill", "create:mechanical_saw"]),
    ("fan+millstone", ["create:encased_fan", "create:millstone"]),
    ("hopper+chest+basin", ["minecraft:hopper", "minecraft:chest", "create:basin"]),
    ("drive train", ["create:gearbox", "create:clutch", "create:gearshift", "create:large_cogwheel",
                     "create:cogwheel", "create:andesite_encased_shaft", "create:shaft",
                     "create:creative_motor"]),
]


def measure(ctl, seconds, settle, perf, stem):
    ctl("wait", settle)
    reply = ctl("bench", seconds, "raw")
    fig = bg.summarize(reply)
    mspt = bg.server_profile(ctl, perf, seconds, stem)
    return {
        "mspt": mspt,
        "fps": fig.get("avg_fps"),
        "cpu_ms": fig.get("cpu.avg_ms"),
        "prepare_ms": fig.get("phases_avg_ms.prepare"),
        "render_ms": fig.get("phases_avg_ms.render"),
        "gpu_ms": fig.get("gpu.avg_ms"),
        "block_entities": ctl("status").get("block_entities"),
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ctl", default=shutil.which("sunrise-ctl") or "sunrise-ctl")
    ap.add_argument("--socket")
    ap.add_argument("--side", type=int, default=5, help="modules per edge of the grid")
    ap.add_argument("--seconds", type=float, default=8)
    ap.add_argument("--settle", type=int, default=100)
    ap.add_argument("--out", type=Path, default=bg.ROOT / "bench-results")
    args = ap.parse_args()

    ctl = bg.Ctl(args.ctl, args.socket)
    ctl("wait-for", "loaded", "--timeout", "120")
    ctl("options-set", "enableVsync", "false")
    ctl("options-set", "maxFps", "260")
    ctl("options-set", "inactivityFpsLimit", "minimized")
    ctl("options-set", "pauseOnLostFocus", "false")
    for line in bg.SETTINGS:
        ctl.cmd(line)

    k = args.side
    bg.factory_build(ctl, k)
    x, y, z = bg.camera(5 * k)
    ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out_dir = args.out / f"factory-ablate-{k ** 3}-{stamp}"
    out_dir.mkdir(parents=True)
    perf = shutil.which(str(bg.ROOT / "core" / "target" / "release" / "sunrise-perf"))
    rows = [("full", measure(ctl, args.seconds, args.settle * 3, perf, out_dir / "full"))]
    print(rows[-1][0], json.dumps(rows[-1][1]), flush=True)
    for name, blocks in STEPS:
        for block in blocks:
            bg.fill_layers(ctl, bg.factory_box(k), f"air replace {block}")
        ctl.cmd("kill @e[type=item]")
        rows.append((f"-{name}", measure(ctl, args.seconds, args.settle, perf, out_dir / name.replace("+", "_").replace(" ", "_"))))
        print(rows[-1][0], json.dumps(rows[-1][1]), flush=True)
    bg.factory_clear(ctl, k)
    ctl.cmd("gamemode spectator")

    out = out_dir / "summary.md"
    md = [f"# Factory ablation, {k ** 3} modules, {stamp}", "",
          "| step | BE | FPS | CPU ms | prepare ms | render ms | GPU ms | MSPT | BE gone | prepare µs per BE gone |",
          "|---|---|---|---|---|---|---|---|---|---|"]
    prev = None
    for name, r in rows:
        gone = per = ""
        if prev:
            n = prev["block_entities"] - r["block_entities"]
            gone = str(n)
            if n > 0:
                per = f"{(prev['prepare_ms'] - r['prepare_ms']) * 1000 / n:.2f}"
        md.append(f"| {name} | {r['block_entities']} | {r['fps']:.0f} | {r['cpu_ms']:.2f} | "
                  f"{r['prepare_ms']:.2f} | {r['render_ms']:.2f} | {r['gpu_ms']:.2f} | {r['mspt']} | {gone} | {per} |")
        prev = r
    out.write_text("\n".join(md) + "\n", encoding="utf-8")
    print("\n".join(md))
    print(f"\nwrote {out}")


if __name__ == "__main__":
    from benchlock import run_locked  # one bench at a time on the machine (tools/benchlock.py)
    run_locked(main, "bench_factory_ablate", mode="measure")
