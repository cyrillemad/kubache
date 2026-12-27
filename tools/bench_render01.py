#!/usr/bin/env python3
"""RENDER-01's client scenes, one launch, one bench-lock hold: the cogwheel cube (spinning and
still) and the render probes (idle presses, unpowered saws, the 125-module factory), with the
game's working set sampled every 2 s. The MP10 half of the measurement is tools/bench_mp.py.

    python tools/bench_render01.py --game core/target/release/kubache.exe --label base

Results: bench-results/render01-<label>-<UTC time>/ (gears/, probe.json, rss.json).
"""
import argparse
import datetime as dt
import json
import os
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(HERE))
import bench_gears as bg  # noqa: E402

WORLD = "render01-bench"


def rss_mib(image="kubache"):
    """Working set of every running `image` process, MiB (Windows: Get-Process)."""
    out = subprocess.run(["powershell", "-NoProfile", "-Command",
                          f"Get-Process -Name {image} -ErrorAction SilentlyContinue | "
                          "ForEach-Object { $_.WorkingSet64 }"], capture_output=True, text=True).stdout
    return [round(int(v) / 2**20, 1) for v in out.split() if v.isdigit()]


def capture_factory(ctl, perf, seconds, out, k=5):
    """The factory again, under a profile capture: both sides' phase summaries beside the run."""
    bg.factory_build(ctl, k)
    x, y, z = bg.camera(5 * k)
    ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
    ctl("wait", 300)
    reply = ctl("profile", "start", "--seconds", round(seconds), check=False)
    ctl("wait", int(seconds * 20) + 40)
    home = ROOT / ".local" / "home"
    path = home / reply["path"] if reply.get("path") else None
    if path and path.exists() and Path(perf).exists():
        for side in ("client", "server"):
            text = subprocess.run([perf, "summary", str(path), "--side", side], capture_output=True,
                                  text=True).stdout
            (out / f"factory-capture.{side}.txt").write_text(text)
    else:
        print(f"no capture: {reply}, perf {perf}", file=sys.stderr)
    bg.factory_clear(ctl, k)
    ctl.cmd("gamemode spectator")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--game", required=True)
    ap.add_argument("--ctl", default=str(ROOT / "core/target/release/sunrise-ctl.exe"))
    ap.add_argument("--label", required=True)
    ap.add_argument("--sizes", default="0,1000,10000")
    ap.add_argument("--seconds", type=float, default=10)
    ap.add_argument("--probe", default="press,saw,factory")
    ap.add_argument("--perf", default=str(ROOT / "core/target/release/sunrise-perf.exe"))
    ap.add_argument("--capture", type=int, default=125,
                    help="modules of the factory captured with sunrise-perf (client and server phases); 0: none")
    ap.add_argument("--template", default=str(ROOT / ".local/render01-template"),
                    help="the world copied fresh for the run (seed 1234, generated once)")
    ap.add_argument("--env", action="append", default=[], metavar="KEY=VALUE", help="for the game")
    args = ap.parse_args()

    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out = ROOT / "bench-results" / f"render01-{args.label}-{stamp}"
    out.mkdir(parents=True)
    home = ROOT / ".local" / "home"
    env = dict(os.environ, SUNRISE_HOME=str(home), **dict(kv.split("=", 1) for kv in args.env))
    game = str(Path(args.game).resolve())
    ctl_exe = str(Path(args.ctl).resolve())
    # Every run opens a fresh copy of one world, so no run leaves blocks behind for the next.
    saves = ROOT / ".local/game/saves"
    world = saves / WORLD
    if world.exists():
        shutil.rmtree(world)
    shutil.copytree(Path(args.template), world)
    launch = [ctl_exe, "launch", "--game", game, "--world", WORLD, "--seed", "1234", "--creative",
              "--wait", "--resources", str(ROOT / ".local/resources"), "--home", str(home)]
    print("launch:", " ".join(launch), flush=True)
    subprocess.run(launch, cwd=ROOT / ".local/game", env=env, check=True, capture_output=True)
    samples = []
    stop = threading.Event()

    def sample():
        while not stop.wait(2):
            samples.append((round(time.time(), 1), rss_mib()))

    sampler = threading.Thread(target=sample, daemon=True)
    sampler.start()
    rss = {}
    try:
        subprocess.run([sys.executable, str(HERE / "bench_gears.py"), "--ctl", ctl_exe, "--sizes", args.sizes,
                        "--seconds", str(args.seconds), "--out", str(out), "--label", args.label],
                       env=env, check=True)
        rss["gears_end"] = time.time()
        subprocess.run([sys.executable, str(HERE / "bench_render_probe.py"), "--ctl", ctl_exe,
                        "--label", f"{args.label}-{stamp}", "--seconds", str(args.seconds), "--only",
                        f"empty,{args.probe}"], env=env, check=True)
        rss["probe_end"] = time.time()
        probe = ROOT / "bench-results" / f"render-probe-{args.label}-{stamp}.json"
        if probe.exists():
            probe.replace(out / "probe.json")
        if args.capture:
            capture_factory(bg.Ctl(ctl_exe), args.perf, args.seconds, out)
    finally:
        stop.set()
        subprocess.run([ctl_exe, "quit"], env=env, capture_output=True)
        time.sleep(5)
        shutil.rmtree(world, ignore_errors=True)
        # The game's own output: sunrise-ctl writes it beside its socket ($SUNRISE_CONTROL, else
        # %TEMP%\sunrise-control.json).
        socket = Path(os.environ.get("SUNRISE_CONTROL")
                      or Path(os.environ.get("TEMP", "/tmp")) / "sunrise-control.json")
        log = socket.with_suffix(".log")
        if log.exists():
            shutil.copy(log, out / "game.log")
    rss["samples"] = samples
    rss["max_mib"] = max((max(s) for _, s in samples if s), default=None)
    (out / "rss.json").write_text(json.dumps(rss, indent=1))
    print(f"wrote {out}")


if __name__ == "__main__":
    from benchlock import run_locked
    run_locked(main, "bench_render01", mode="measure")
