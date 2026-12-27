"""Belt probe: the factory scene with belts full of items ("loaded"), then with the feed cut and the
belts run dry ("empty"). Client FPS and frame times plus the server capture for both states.

Launch the game first (world kubache-bench, creative), then:
    python -I tools/bench_belt_probe.py [LABEL] [--k 5]
Results: bench-results/LABEL/{loaded,empty}.server.txt and lines `loaded {...}` / `empty {...}` on stdout.
Takes the bench lock (tools/benchlock.py) for its whole run.
"""
import argparse
import json
import sys
from pathlib import Path


def main():
    p = argparse.ArgumentParser()
    p.add_argument("label", nargs="?", default="factory-beltprobe-125")
    p.add_argument("--k", type=int, default=5, help="modules per side (k*k*k modules)")
    p.add_argument("--ctl", default=None, help="sunrise-ctl.exe (default: core/target/release)")
    a = p.parse_args()
    import bench_gears as bg
    import bench_factory_ablate as ab
    ctl = bg.Ctl(a.ctl or str(bg.ROOT / "core/target/release/sunrise-ctl.exe"))
    ctl("options-set", "pauseOnLostFocus", "false")
    for line in bg.SETTINGS:
        ctl.cmd(line)
    k = a.k
    out = bg.ROOT / "bench-results" / a.label
    out.mkdir(parents=True, exist_ok=True)
    perf = str(bg.ROOT / "core/target/release/sunrise-perf.exe")
    bg.factory_build(ctl, k)
    x, y, z = bg.camera(5 * k)
    ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
    r = ab.measure(ctl, 8, 300, perf, out / "loaded")
    print("loaded", json.dumps(r), flush=True)
    # Cut the feed: the chest over each module's input hopper, and the hopper. Let the belts run dry.
    for x0, y0, z0 in bg.factory_modules(k):
        ctl.cmd(f"setblock {x0 + 1} {y0 + 2} {z0 + 1} air")
        ctl.cmd(f"setblock {x0 + 1} {y0 + 1} {z0 + 1} air")
    ctl("wait", 600)
    ctl.cmd("kill @e[type=item]")
    r = ab.measure(ctl, 8, 100, perf, out / "empty")
    print("empty", json.dumps(r), flush=True)
    bg.factory_clear(ctl, k)
    ctl.cmd("gamemode spectator")


if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python -I` leaves the script's folder out
    from benchlock import run_locked
    run_locked(main, "bench_belt_probe", mode="measure")
