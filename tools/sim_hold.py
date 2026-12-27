#!/usr/bin/env python3
"""SIM-S3 acceptance (CHUNKLOAD-02): the five megafactories of the S0 stand work with no player near, held
by chunk loading mode `active` alone (docs/create-port/chunkload.md, sim-pipeline.md section S3).

    python tools/sim_hold.py --game <kubache.exe> --bin <dir with sunrise-ctl/-perf> --label L [--idle 1]

One run, under the machine lock (measure), on a copy of the `sim-mega5` template:

  1. `chunkload.cfg`: mode active, max_chunks 1024, idle_minutes --idle; server.properties keeps the
     vanilla pause-when-empty-seconds=60 (the core keeps a server with mod tickets awake);
  2. `/forceload` the five copies for --grab s, so their machines work and mode active takes them;
     then `/forceload remove all`: from here only the mod's tickets hold them;
  3. --warmup s, then --reps windows: MSPT, RSS, TPS ("held");
  4. the server stops and starts again on the same world, no forceload, no player: a window ("restart");
  5. copy 0 is stopped (its 32 water sources removed): it must be let go after --idle minutes; a
     window after that ("stopped").

The `chunkload holds ...` lines of the server log say what is held at each step. The stand's
`chunkload.cfg` is put back as it was at the end.
"""
import argparse
import json
import os
import re
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bench_mp as mp  # noqa: E402
import factory_stand as fs  # noqa: E402
import sim_scene as sc  # noqa: E402
import sim_stand as ss  # noqa: E402

CFG = ss.SERVER_DIR / "sunrise-mod-data" / "create" / "chunkload.cfg"
HOLDS = re.compile(r"chunkload holds (\d+) of max \d+ chunks of (\d+) working factories, (\d+) wait")
log = fs.log


def holds(server, since=0):
    """(chunks, factories, waiting) of the last `chunkload holds` line after line `since`."""
    for line in reversed(server.lines[since:]):
        m = HOLDS.search(line)
        if m:
            return tuple(int(g) for g in m.groups())
    return None


def start(args, out, name):
    d = out / name
    d.mkdir()
    server = mp.Server(args, d)
    server.prepare()
    props = server.dir / "server.properties"
    props.write_text(props.read_text().replace("pause-when-empty-seconds=0", "pause-when-empty-seconds=60"))
    server.start(timeout=300)
    for line in ss.SETTINGS:
        server.console(line)
    return server


def run(a):
    t = ss.tools(a.bin)
    game = Path(a.game).resolve()
    out = ss.OUT / a.label
    if out.exists():
        sys.exit(f"{out} exists: pick a new label")
    out.mkdir(parents=True)
    if fs.kubache_running():
        sys.exit("kubache.exe is already running")
    world = f"stand-{a.label}"
    rec = {"label": a.label, "idle_minutes": a.idle, **fs.exe_info(game), "heads": fs.heads(),
           "quiet_before": fs.wait_quiet(), "reps": [], "holds": {}}
    old_cfg = CFG.read_text(encoding="utf-8") if CFG.exists() else None
    CFG.parent.mkdir(parents=True, exist_ok=True)
    CFG.write_text(f"mode = active\nmax_chunks = 1024\nidle_minutes = {a.idle}\n", encoding="utf-8")
    path = fs.copy_world("sim-mega5", ss.SERVER_DIR, world)
    args = ss.server_args(world, 1)
    args.game = str(game)
    args.server_env = ["KUBACHE_FACTORY=new"]
    server = rss = None
    watch = fs.Watch()

    def window(name):
        p, z0, z1 = ss.capture(server, a.seconds, name)
        rec["reps"].append(ss.capture_fig(t, out, name, p, rss, watch, z0, z1))

    try:
        server = start(args, out, "first")
        rss = ss.Rss(server.proc.pid)
        for copy in range(5):
            x0, _, z0, x1, _, z1 = sc.copy_box(copy)
            server.console(f"forceload add {x0} {z0} {x1} {z1}")
        time.sleep(a.grab)
        rec["holds"]["forceload"] = holds(server)
        log("with forceload:", rec["holds"]["forceload"])
        server.console("forceload remove all")
        mark = len(server.lines)
        time.sleep(a.warmup)
        rec["holds"]["held"] = holds(server, mark) or holds(server)
        log("held:", rec["holds"]["held"])
        for r in range(a.reps):
            window(f"held{r}")
        rss.stop()
        server.stop(timeout=180)
        fs.wait_exit()

        server = start(args, out, "restart")
        rss = ss.Rss(server.proc.pid)
        time.sleep(a.warmup)
        rec["holds"]["restart"] = holds(server)
        log("after restart:", rec["holds"]["restart"])
        window("restart")

        for cell in sc.cells(0):
            server.console(f"setblock {cell.x} {cell.y - 2} {cell.z - 3} minecraft:air")
        rec["stopped_at"] = time.time()
        mark = len(server.lines)
        deadline = time.time() + a.idle * 60 + 120
        while time.time() < deadline:
            time.sleep(5)
            h = holds(server, mark)
            if h and h[1] < 5:
                rec["holds"]["stopped"] = h
                rec["released_after_s"] = round(time.time() - rec["stopped_at"])
                break
        log("after stopping copy 0:", rec["holds"].get("stopped"), rec.get("released_after_s"))
        time.sleep(20)
        window("stopped")
    finally:
        if rss:
            rss.stop()
        if server:
            server.stop(timeout=180)
        watch.stop()
        fs.wait_exit()
        if old_cfg is None:
            CFG.unlink(missing_ok=True)
        else:
            CFG.write_text(old_cfg, encoding="utf-8")
        if not a.keep:
            fs.drop_world(path)
    (out / "driver.json").write_text(json.dumps(rec, indent=1), encoding="utf-8")
    for f in rec["reps"]:
        print(f"| {f['name']} | tps {f.get('tps')} | mspt {f.get('mspt_avg')} | p95 {f.get('mspt_p95_worst_s')} "
              f"| rss {f.get('rss_mb_avg')} | chunks {f.get('chunks')} |")
    print("holds:", json.dumps(rec["holds"]), "released after", rec.get("released_after_s"), "s")
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--game", required=True)
    ap.add_argument("--bin", required=True)
    ap.add_argument("--label", required=True)
    ap.add_argument("--idle", type=int, default=1, help="idle_minutes for the run")
    ap.add_argument("--grab", type=int, default=45, help="seconds under /forceload before it is removed")
    ap.add_argument("--warmup", type=int, default=75)
    ap.add_argument("--seconds", type=int, default=16)
    ap.add_argument("--reps", type=int, default=2)
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    os.environ.setdefault("SUNRISE_HOME", str(fs.HOME))  # the pinned jars, as factory_stand runs it
    fs.locked(f"sim_hold {a.label}", lambda: run(a), mode="measure")


if __name__ == "__main__":
    main()
