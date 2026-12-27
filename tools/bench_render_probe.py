#!/usr/bin/env python3
"""Render probes for the instanced-partials change (docs/fronts/render.md, phase 2).

  P1: a 10x10x10 grid of idle, powered mechanical presses (lines along z, one creative motor each).
  P2: a 10x10x10 cube of unpowered mechanical saws.
  factory: bench_gears.py's factory scene at 125 modules.

Run once per game launch; launch with KUBACHE_KINETIC_INSTANCING=off for the CPU-path baseline:

    python tools/bench_render_probe.py --ctl core/target/release/sunrise-ctl.exe --label on
"""
import argparse
import json
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench_gears as bg  # noqa: E402

SIDE = 10


def grid_box():
    x0 = bg.ORIGIN_X - SIDE // 2
    z0 = bg.ORIGIN_Z + bg.GAP + SIDE
    return x0, bg.BASE_Y, z0, x0 + SIDE - 1, bg.BASE_Y + SIDE - 1, z0 + SIDE - 1


def bench(ctl, seconds, settle):
    ctl("wait", settle)
    fig = bg.summarize(ctl("bench", seconds, "raw"))
    return {
        "fps": round(fig.get("avg_fps", 0), 1),
        "cpu_ms": round(fig.get("cpu.avg_ms", 0), 3),
        "prepare_ms": round(fig.get("phases_avg_ms.prepare", 0), 3),
        "render_ms": round(fig.get("phases_avg_ms.render", 0), 3),
        "gpu_ms": round(fig.get("gpu.avg_ms", 0), 3),
        "block_entities": ctl("status").get("block_entities"),
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ctl", default=shutil.which("sunrise-ctl") or "sunrise-ctl")
    ap.add_argument("--label", required=True)
    ap.add_argument("--seconds", type=float, default=8)
    ap.add_argument("--settle", type=int, default=200)
    ap.add_argument("--only", default="empty,press,saw,factory")
    args = ap.parse_args()
    only = set(args.only.split(","))

    ctl = bg.Ctl(args.ctl)
    ctl("wait-for", "loaded", "--timeout", "120")
    ctl("options-set", "enableVsync", "false")
    ctl("options-set", "maxFps", "260")
    ctl("options-set", "inactivityFpsLimit", "minimized")
    ctl("options-set", "pauseOnLostFocus", "false")
    for line in bg.SETTINGS:
        ctl.cmd(line)
    ctl.cmd("kill @e[type=!minecraft:player]")

    res = {}
    x, y, z = bg.camera(SIDE)
    ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
    box = grid_box()
    x0, y0, z0, x1, y1, z1 = box
    if "empty" in only:
        res["empty"] = bench(ctl, args.seconds, args.settle)
        print("empty", json.dumps(res["empty"]), flush=True)
    if "press" in only:
        # facing=north: the shaft runs along z, so a line along z turns from one motor south-facing in front.
        bg.fill_layers(ctl, box, "create:mechanical_press[facing=north]")
        for px in range(x0, x1 + 1):
            for py in range(y0, y1 + 1):
                ctl.cmd(f"setblock {px} {py} {z0 - 1} create:creative_motor[facing=south]")
        res["press"] = bench(ctl, args.seconds, args.settle)
        print("press", json.dumps(res["press"]), flush=True)
        bg.fill_layers(ctl, (x0, y0, z0 - 1, x1, y1, z1), "air")
    if "saw" in only:
        bg.fill_layers(ctl, box, "create:mechanical_saw[facing=up,axis_along_first=false,flipped=false]")
        res["saw"] = bench(ctl, args.seconds, args.settle)
        print("saw", json.dumps(res["saw"]), flush=True)
        bg.fill_layers(ctl, box, "air")
    if "factory" in only:
        k = 5
        bg.factory_build(ctl, k)
        x, y, z = bg.camera(5 * k)
        ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
        res["factory"] = bench(ctl, args.seconds, args.settle + 100)
        print("factory", json.dumps(res["factory"]), flush=True)
        bg.factory_clear(ctl, k)
        ctl.cmd("gamemode spectator")

    out = bg.ROOT / "bench-results" / f"render-probe-{args.label}.json"
    out.write_text(json.dumps(res, indent=1))
    print(f"wrote {out}")


if __name__ == "__main__":
    from benchlock import run_locked  # one bench at a time on the machine (tools/benchlock.py)
    run_locked(main, "bench_render_probe", mode="measure")
