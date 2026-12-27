#!/usr/bin/env python3
"""Creative inventory bench for GUI item icons (front "icons", docs/fronts/icons.md).

Each run launches a fresh world (launch_factory's), turns creative on and measures:
  world          no screen open
  open_hitch     the slowest frame of the first second after opening the Create tab
  create         the Create tab (page 2 of the tabs), 45 machines and tools
  create_scroll  the same tab scrolled 3 rows down
  create_blocks  the Create building blocks tab
  vanilla        the vanilla building blocks tab
Screenshots of each screen go to .local/icons-shots/<label>/ (first run only).

    python tools/bench_icons.py --game <kubache.exe> --label before --runs 3
    python tools/bench_icons.py --game <kubache.exe> --label after-off --env SUNRISE_GUI_ITEM_BAKE=off
"""
import argparse
import json
import os
import statistics
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench_gears as bg  # noqa: E402
import launch_factory as lf  # noqa: E402
from benchlock import run_locked  # noqa: E402

MAIN_CTL = lf.CTL
AWAY = (400, 230)  # GUI pixel outside the inventory panel: no tooltip, no hover
SCENES = ["world", "open_hitch", "create", "create_scroll", "create_blocks", "vanilla"]


def figures(reply):
    return {
        "fps": round(reply.get("avg_fps", 0), 1),
        "p50_ms": round(reply.get("p50_ms", 0), 2),
        "p99_ms": round(reply.get("p99_ms", 0), 2),
        "max_ms": round(reply.get("max_ms", 0), 2),
        "prepare_ms": round(reply.get("phases_avg_ms", {}).get("prepare", 0), 3),
        "render_ms": round(reply.get("phases_avg_ms", {}).get("render", 0), 3),
        "gpu_ms": round(reply.get("gpu", {}).get("avg_ms", 0), 3),
    }


def one_run(args, jar, run, shots):
    folder = Path(tempfile.mkdtemp(prefix="icons-bench-", dir=lf.LOCAL))
    ctl = lf.launch(folder, jar, False)
    res = {}
    try:
        ctl("wait-for", "loaded", "--timeout", 180)
        for key, value in [("enableVsync", "false"), ("maxFps", "260"), ("pauseOnLostFocus", "false"),
                           ("inactivityFpsLimit", "minimized")]:
            ctl("options-set", key, value)
        if ctl("state").get("paused"):
            ctl("key", "esc", "tap")
        for line in bg.SETTINGS[:-1]:  # all but spectator
            ctl.cmd(line)
        ctl.cmd("gamemode creative")
        ctl("look", 0, 20)
        ctl("wait", 100)

        def shot(name):
            if shots:
                ctl("screenshot", str(shots / f"{name}.png"))

        def bench(name):
            ctl("click-at", *AWAY)
            ctl("wait", args.settle)
            shot(name)
            res[name] = figures(ctl("bench", args.seconds))
            print(f"run {run} {name:14} {json.dumps(res[name])}", flush=True)

        bench("world")
        ctl("open-inventory")
        ctl("click-at", *AWAY)
        ctl("wait", 20)
        ctl("stats", "reset")
        ctl("click-button", ">")  # page 2 opens on the Create tab
        ctl("click-at", *AWAY)
        ctl("wait", 20)
        res["open_hitch"] = figures(ctl("stats"))
        print(f"run {run} {'open_hitch':14} {json.dumps(res['open_hitch'])}", flush=True)
        bench("create")
        ctl("scroll-at", 200, 120, -3)
        bench("create_scroll")
        ctl("scroll-at", 200, 120, 10)
        ctl("click-at", 156, 40)  # the second tab of page 2
        bench("create_blocks")
        ctl("click-button", "<")
        ctl("click-at", 130, 40)  # the first tab of page 1
        bench("vanilla")
    finally:
        ctl("quit", check=False)
    return res


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--game", type=Path, required=True)
    ap.add_argument("--ctl", type=Path)
    ap.add_argument("--label", required=True)
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--seconds", type=float, default=6)
    ap.add_argument("--settle", type=int, default=40)
    ap.add_argument("--env", action="append", default=[], help="KEY=VALUE for the game")
    args = ap.parse_args()
    for pair in args.env:
        key, _, value = pair.partition("=")
        os.environ[key] = value
    lf.GAME = args.game.resolve()  # the game starts in its own folder
    lf.CTL = args.ctl or (lf.CTL if lf.CTL.is_file() else MAIN_CTL)
    jar = lf.prepare(False)
    runs = []
    for run in range(1, args.runs + 1):
        shots = None
        if run == 1:
            shots = lf.LOCAL / "icons-shots" / args.label
            shots.mkdir(parents=True, exist_ok=True)
        runs.append(one_run(args, jar, run, shots))
    summary = {}
    for scene in SCENES:
        rows = [r[scene] for r in runs if scene in r]
        summary[scene] = {k: round(statistics.median(row[k] for row in rows), 3) for k in rows[0]}
    out = bg.ROOT / "bench-results" / f"icons-{args.label}.json"
    out.parent.mkdir(exist_ok=True)
    out.write_text(json.dumps({"label": args.label, "game": str(args.game), "env": args.env,
                               "runs": runs, "median": summary}, indent=1))
    print(f"median of {len(runs)} runs:")
    for scene, row in summary.items():
        print(f"  {scene:14} {json.dumps(row)}")
    print(f"wrote {out}")


if __name__ == "__main__":
    run_locked(main, "bench_icons", mode="measure")
