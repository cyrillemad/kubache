#!/usr/bin/env python3
"""The factory stand: dev-map templates, runs on a fresh copy of a template, the conservation check
(old core against new) and the A/B against the baseline. Instructions: docs/create-port/factory-stand.md.

A template is a world built once by the existing builders and kept in <main checkout>/.local/bench-templates/
<name>/ (never committed; worlds are private). Every run copies it into a temporary world, the game opens the
copy, and the copy is deleted afterwards: no run leaves blocks or items behind for the next.

    python tools/factory_stand.py template probe125 --game <kubache.exe>    # belt probe 125 (k=5)
    python tools/factory_stand.py template mp10 --game <kubache.exe>        # 3 factories x 125, for 10 players
    python tools/factory_stand.py template ledger --game <kubache.exe>      # the conservation scenes
    python tools/factory_stand.py list
    python tools/factory_stand.py run probe125 --game <exe> --mode new --label s2-probe-r1
    python tools/factory_stand.py run mp10 --game <exe> --mode new --label s2-mp10
    python tools/factory_stand.py ledger --game <exe> [--old-game <exe>] --label s2-ledger
    python tools/factory_stand.py ab probe125 --game <exe> --mode new --runs 3 --label s2-new [--ref <dir>...]
    python tools/factory_stand.py table <run dir>... [--ref <run dir>...]

Every command that uses the game takes the bench lock (tools/benchlock.py) for its whole run. Results go to
bench-results/stand/<label>/ of this checkout.
"""
import argparse
import datetime as dt
import json
import os
import re
import shutil
import statistics as st
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(HERE))
import bench_gears as bg  # noqa: E402
import bench_factory_ablate as ab  # noqa: E402


def _main_checkout():
    r = subprocess.run(["git", "-C", str(ROOT), "rev-parse", "--path-format=absolute", "--git-common-dir"],
                       capture_output=True, text=True)
    return Path(r.stdout.strip()).parent if r.returncode == 0 else ROOT


MAIN = _main_checkout()
LOCAL = MAIN / ".local"
TEMPLATES = LOCAL / "bench-templates"
GAME_DIR = LOCAL / "game"
SAVES = GAME_DIR / "saves"
HOME = LOCAL / "home"
RES = LOCAL / "resources"
SERVER_DIR = LOCAL / "bench-server"
RELEASE = MAIN / "core" / "target" / "release"
CTL = RELEASE / "sunrise-ctl.exe"
PERF = RELEASE / "sunrise-perf.exe"
BOTS = RELEASE / "sunrise-bots.exe"
OUT = ROOT / "bench-results" / "stand"
BUSY = ("rustc.exe", "cargo.exe", "link.exe", "lld-link.exe", "clang.exe", "zig.exe", "factorio.exe")
PROBE_K = 5

# Spec §6 thresholds: belt time and belt traffic per player must drop at least this many times.
THRESHOLD = 5.0


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, flush=True)


def stamp():
    return dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")


def git(cwd, *a):
    r = subprocess.run(["git", "-C", str(cwd), *a], capture_output=True, text=True)
    return r.stdout.strip()


def heads():
    return {"root": git(ROOT, "rev-parse", "--short", "HEAD"),
            "mod": git(ROOT / "mods/create-sunrise", "rev-parse", "--short", "HEAD"),
            "core": git(ROOT / "core", "rev-parse", "--short", "HEAD"),
            "mod_dirty": git(ROOT / "mods/create-sunrise", "status", "--short", "--untracked-files=no")}


def exe_info(game):
    p = Path(game)
    return {"exe": str(p), "exe_mtime": time.strftime("%Y-%m-%dT%H:%M:%S", time.localtime(p.stat().st_mtime))}


# --- the machine ------------------------------------------------------------------------------------------

class Watch:
    """Every 3 s: system CPU and the busy processes that are not this run's. A kubache.exe that was running
    before the run started is someone else's (a dirty run); one started during the run is ours."""

    def __init__(self):
        import psutil
        self.psutil = psutil
        self.foreign = {p.pid for p in psutil.process_iter(["name"]) if (p.info["name"] or "").lower() == "kubache.exe"}
        self.rows = []
        self._stop = threading.Event()
        psutil.cpu_percent(None)
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        while not self._stop.wait(3.0):
            busy = set()
            for p in self.psutil.process_iter(["name", "pid"]):
                n = (p.info["name"] or "").lower()
                if n in BUSY or (n == "kubache.exe" and p.info["pid"] in self.foreign):
                    busy.add(n)
            self.rows.append((time.time(), self.psutil.cpu_percent(None), sorted(busy)))

    def stop(self):
        self._stop.set()

    def window(self, lo, hi):
        rows = [r for r in self.rows if lo - 3 <= r[0] <= hi]
        busy = sorted({b for r in rows for b in r[2]})
        cpu = [r[1] for r in rows]
        return {"busy": busy, "cpu_avg": round(sum(cpu) / len(cpu), 1) if cpu else None,
                "cpu_max": round(max(cpu), 1) if cpu else None, "dirty": bool(busy)}


def wait_quiet(limit=12.0, max_wait=1800):
    """Wait (at most max_wait s) until no build runs and the CPU is below `limit` %; returns what was seen."""
    import psutil
    t0, said = time.time(), None
    while True:
        busy = sorted({(p.info["name"] or "").lower() for p in psutil.process_iter(["name"])} & set(BUSY + ("kubache.exe",)))
        cpu = psutil.cpu_percent(interval=5)
        if not busy and cpu < limit:
            return {"cpu": cpu, "waited_s": round(time.time() - t0), "quiet": True}
        if time.time() - t0 > max_wait:
            log("machine still busy after", max_wait, "s:", busy, cpu)
            return {"cpu": cpu, "busy": busy, "waited_s": round(time.time() - t0), "quiet": False}
        now = f"{busy} cpu {cpu:.0f}"
        if now != said:
            log("waiting for a quiet machine:", now)
            said = now
        time.sleep(15)


def kubache_running():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq kubache.exe", "/FO", "CSV", "/NH"],
                         capture_output=True, text=True).stdout
    return "kubache.exe" in out.lower()


def wait_exit(seconds=180):
    for _ in range(seconds):
        if not kubache_running():
            return True
        time.sleep(1)
    return False


class Tail:
    """Lines appended to a file, with the wall-clock time each was read."""

    def __init__(self, path):
        self.path, self.lines, self.stop = Path(path), [], False
        self._t = threading.Thread(target=self._run, daemon=True)
        self._t.start()

    def _run(self):
        while not self.path.exists() and not self.stop:
            time.sleep(0.2)
        if not self.path.exists():
            return
        with open(self.path, encoding="utf-8", errors="replace") as f:
            buf = ""
            while True:
                chunk = f.read()
                if chunk:
                    buf += chunk
                    *full, buf = buf.split("\n")
                    now = time.time()
                    self.lines.extend((now, ln) for ln in full)
                elif self.stop:
                    break
                else:
                    time.sleep(0.2)

    def close(self):
        time.sleep(0.5)
        self.stop = True
        self._t.join(timeout=5)


# --- worlds -----------------------------------------------------------------------------------------------

def template_dir(name):
    return TEMPLATES / name


def template_meta(name):
    p = template_dir(name) / "meta.json"
    if not p.exists():
        sys.exit(f"no template {name}: make it with `factory_stand.py template {name} --game <exe>`")
    return json.loads(p.read_text(encoding="utf-8"))


def copy_world(name, dest_parent, world):
    """The template's world copied to dest_parent/world (which must not exist)."""
    src = template_dir(name) / "world"
    dst = Path(dest_parent) / world
    if dst.exists():
        sys.exit(f"{dst} exists")
    shutil.copytree(src, dst)
    # A session lock left in a copy would refuse the open.
    for lock in dst.rglob("session.lock"):
        lock.unlink()
    return dst


def drop_world(path):
    if path and Path(path).exists():
        shutil.rmtree(path, ignore_errors=True)


def game_env(mode, ledger, logname=None, probe=True):
    env = dict(os.environ, SUNRISE_HOME=str(HOME))
    env.pop("KUBACHE_FACTORY", None)
    env.pop("KUBACHE_FACTORY_LEDGER", None)
    if mode:
        env["KUBACHE_FACTORY"] = mode
    if ledger:
        env["KUBACHE_FACTORY_LEDGER"] = "1"
    if probe:
        env["KUBACHE_CREATE_PROBE"] = "1"
    if logname:
        env["CREATE_DEBUG_LOG"] = logname
    return env


def launch_sp(game, world, env, creative=False):
    args = [str(CTL), "launch", "--game", str(game), "--world", world, "--seed", "1234",
            "--resources", str(RES), "--home", str(HOME), "--wait"] + (["--creative"] if creative else [])
    r = subprocess.run(args, cwd=GAME_DIR, env=env, capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit(f"launch failed ({r.returncode}): {r.stdout[-600:]} {r.stderr[-600:]}")
    ctl = bg.Ctl(str(CTL))
    ctl("wait-for", "loaded", "--timeout", "240")
    for k, v in (("enableVsync", "false"), ("maxFps", "260"), ("inactivityFpsLimit", "minimized"),
                 ("pauseOnLostFocus", "false")):
        ctl("options-set", k, v)
    if any(b.get("label") == "Back to Game" for b in ctl("screen").get("buttons") or []):
        ctl("key", "esc", "tap")
    return ctl


def quit_game(ctl):
    ctl("quit", check=False)
    if not wait_exit():
        sys.exit("the game did not exit after quit")


# --- templates --------------------------------------------------------------------------------------------

def write_template(name, world_path, game, extra):
    d = template_dir(name)
    if (d / "world").exists():
        old = d.with_name(f"{name}.old-{stamp()}")
        d.rename(old)
        log("previous template kept at", old)
    d.mkdir(parents=True, exist_ok=True)
    shutil.move(str(world_path), str(d / "world"))
    meta = {"name": name, "made": stamp(), **exe_info(game), "heads": heads(), **extra}
    (d / "meta.json").write_text(json.dumps(meta, indent=1), encoding="utf-8")
    log("template", name, "->", d)


def template_probe(game):
    world = f"tpl-probe125-{stamp()}"
    env = game_env("old", False, probe=False)
    ctl = launch_sp(game, world, env, creative=True)
    try:
        for line in bg.SETTINGS:
            ctl.cmd(line)
        ctl.cmd("kill @e[type=!minecraft:player]")
        ctl.cmd("give @s minecraft:stick 1")  # factory_build starts with `clear @s`
        t0 = time.time()
        bg.factory_build(ctl, PROBE_K)
        x, y, z = bg.camera(5 * PROBE_K)
        ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
        ctl.cmd("gamemode spectator")
        ctl("wait", 200)
        log(f"built {PROBE_K ** 3} modules in {time.time() - t0:.0f} s")
    finally:
        quit_game(ctl)
    write_template("probe125", SAVES / world, game, {"kind": "sp", "k": PROBE_K,
                                                     "camera": [x, round(y, 2), z]})


def template_mp(game):
    world = f"tpl-mp10-{stamp()}"
    cmd = [sys.executable, "-I", str(HERE / "bench_mp.py"), "--ctl", str(CTL), "--perf", str(PERF), "--bots", str(BOTS),
           "--mode", "dedicated", "--players", "10", "--factories", "3", "--side", "5", "--accept-eula",
           "--client", "launch", "--build-only", "--world", world, "--label", "template", "--game", str(game),
           "--server-dir", str(SERVER_DIR), "--client-cwd", str(GAME_DIR), "--client-home", str(HOME),
           "--resources", str(RES), "--out", str(OUT / "templates")]
    env = game_env("old", False, probe=False)
    log(" ".join(cmd))
    r = subprocess.run(cmd, cwd=ROOT, env=env)
    if r.returncode != 0:
        sys.exit(f"bench_mp --build-only failed ({r.returncode})")
    wait_exit()
    write_template("mp10", SERVER_DIR / world, game, {"kind": "server", "players": 10, "factories": 3, "side": 5})


def template_ledger(game):
    import stand_scenes as sc
    world = f"tpl-ledger-{stamp()}"
    env = game_env("old", False, probe=False)
    ctl = launch_sp(game, world, env, creative=True)
    try:
        info = sc.build_all(ctl)
    finally:
        quit_game(ctl)
    write_template("ledger", SAVES / world, game, {"kind": "sp", **info})


# --- probe logs (the belt-time figure of the baseline, docs/create-port/factory-baseline.md) --------------

T_RE = re.compile(r"\[probe\] t (\S+) ([\d.]+) us/tick ([\d.]+) calls/tick max ([\d.]+) us")
N_RE = re.compile(r"\[probe\] n (\S+) ([\d.]+)/tick")
H_RE = re.compile(r"\[probe\] report over (\d+) server ticks")


def probe_reports(lines):
    out, cur = [], None
    for wall, line in lines:
        if m := H_RE.search(line):
            cur = {"end": wall, "ticks": int(m.group(1)), "t": {}, "n": {}}
            out.append(cur)
        elif cur is not None and (m := T_RE.search(line)):
            cur["t"][m.group(1)] = float(m.group(2))
        elif cur is not None and (m := N_RE.search(line)):
            cur["n"][m.group(1)] = float(m.group(2))
    return out


def probe_mean(reps):
    w = sum(r["ticks"] for r in reps) or 1
    keys_t = sorted({k for r in reps for k in r["t"]})
    keys_n = sorted({k for r in reps for k in r["n"]})
    return ({k: sum(r["t"].get(k, 0) * r["ticks"] for r in reps) / w for k in keys_t},
            {k: sum(r["n"].get(k, 0) * r["ticks"] for r in reps) / w for k in keys_n})


# The new core's own probe spans (stage 2): its whole subsystem tick ("factory", the phase and the
# publishing), and its share of saving (the attachment's encoding at a chunk's save).
# Ticks between opening the template and the loaded window: past the load's tail (chunks, lighting,
# first saves), which at 300 ticks still raised MSPT by ~2 ms over the baseline.
WARMUP = 1200
NEW_TICK_KEYS = ("factory",)
NEW_SAVE_KEYS = ("factory.persist.encode", "factory.persist.chunk_save")
NEW_NET_BYTES = ("net.create:belt2.bytes",)


def belt_time(t, n):
    """Belt time per server tick, µs (spec §6: the lines' tick + their share of saving + their sending).
    Old path as in the baseline; the new core's spans are added (they are 0 on the old path)."""
    tick = t.get("transport.belt", 0) + sum(t.get(k, 0) for k in NEW_TICK_KEYS)
    send = t.get("belt.send_belts", 0) + t.get("belt.state_writes", 0) + t.get("belt.flush_shown", 0)
    keys = {k: v for k, v in n.items() if k.startswith("entity_data.changed_key.")}
    belt_keys = sum(v for k, v in keys.items() if k.endswith(".Belt"))
    share = belt_keys / sum(keys.values()) if keys and sum(keys.values()) else 0.0
    save_other = t.get("persist.write_entities", 0) - t.get("belt.flush_shown", 0)
    save = save_other + share * t.get("persist.flush", 0) + sum(t.get(k, 0) for k in NEW_SAVE_KEYS)
    return {"tick": tick, "send": send, "save": save, "save_share": share, "total": tick + send + save}


def belt_bytes_per_tick(n):
    return n.get("net.create:belt.bytes", 0) + sum(n.get(k, 0) for k in NEW_NET_BYTES)


def kib_s(bytes_per_tick):
    return bytes_per_tick * 20 / 1024


def server_summary(path):
    p = Path(path)
    if not p.exists():
        return {}
    text = p.read_text(encoding="utf-8", errors="replace")

    def g(pat):
        m = re.search(pat, text)
        return float(m.group(1).replace(",", "")) if m else None
    return {"mspt": g(r"MSPT avg ([\d.]+)"), "p95": g(r"worst-second p95 ([\d.]+)"),
            "net_out_kib_s": g(r"net\s+out ([\d,.]+) KiB/s"), "player_p50_kib_s": g(r"per player out p50 ([\d,.]+) KiB/s"),
            "player_max_kib_s": g(r"p95 [\d,.]+ KiB/s max ([\d,.]+) KiB/s")}


# --- runs -------------------------------------------------------------------------------------------------

def new_out(label):
    out = OUT / label
    if out.exists():
        sys.exit(f"{out} exists: pick a new label")
    out.mkdir(parents=True)
    return out


def run_probe(game, mode, label, ledger=False, keep=False):
    """Belt probe 125 on a copy of the probe125 template: 'loaded' (300 ticks after the world opens, 8 s of
    frames and a server capture), then the feed cut and the belts run dry for 600 ticks, 'empty'."""
    meta = template_meta("probe125")
    out = new_out(label)
    if kubache_running():
        sys.exit("kubache.exe is already running")
    world = f"stand-{label}"
    logname = f"stand-{label}.log"
    logpath = GAME_DIR / "sunrise-mod-data/create" / logname
    if logpath.exists():
        logpath.unlink()
    rec = {"label": label, "scene": "probe125", "mode": mode, "ledger": ledger, "template": meta.get("made"),
           **exe_info(game), "heads": heads(), "quiet_before": wait_quiet(), "stamps": []}
    path = copy_world("probe125", SAVES, world)
    os.environ["SUNRISE_HOME"] = str(HOME)
    watch = Watch()
    tail = Tail(logpath)
    perf = str(PERF)
    ctl = None
    try:
        ctl = launch_sp(game, world, game_env(mode, ledger, logname))
        for line in bg.SETTINGS:
            ctl.cmd(line)
        x, y, z = meta["camera"]
        ctl.cmd(f"tp @s {x} {y} {z} 0 0")

        def emit(name, r):
            rec["stamps"].append((time.time(), f"{name} {json.dumps(r)}"))
            log(name, json.dumps(r))
        r = ab.measure(ctl, 8, WARMUP, perf, out / "loaded")
        emit("loaded", r)
        rec["status_loaded"] = {k: v for k, v in ctl("status").items() if k in ("block_entities", "chunks", "fps")}
        ctl("screenshot", out / "loaded.png", check=False)  # the belts as the client draws them
        for x0, y0, z0 in bg.factory_modules(PROBE_K):
            ctl.cmd(f"setblock {x0 + 1} {y0 + 2} {z0 + 1} air")
            ctl.cmd(f"setblock {x0 + 1} {y0 + 1} {z0 + 1} air")
        ctl("wait", 600)
        ctl.cmd("kill @e[type=item]")
        r = ab.measure(ctl, 8, 100, perf, out / "empty")
        emit("empty", r)
    finally:
        if ctl:
            quit_game(ctl)
        watch.stop()
        tail.close()
        if not keep:
            drop_world(path)
    rec["probe_lines"] = tail.lines
    rec["windows"] = {name: watch.window(w - 23, w) for w, line in rec["stamps"] for name in [line.split(" ", 1)[0]]}
    (out / "driver.json").write_text(json.dumps(rec, indent=1), encoding="utf-8")
    log("run", label, "done; windows", rec["windows"])
    return out


def run_mp(game, mode, label, ledger=False, keep=False, reps=3):
    """The alpha scene on a copy of the mp10 template: bench_mp.py --prebuilt, dedicated server, 10 players."""
    template_meta("mp10")
    out = new_out(label)
    if kubache_running():
        sys.exit("kubache.exe is already running")
    world = f"stand-{label}"
    logname = f"stand-{label}.log"
    logpath = SERVER_DIR / "sunrise-mod-data/create" / logname
    if logpath.exists():
        logpath.unlink()
    rec = {"label": label, "scene": "mp10", "mode": mode, "ledger": ledger, **exe_info(game), "heads": heads(),
           "quiet_before": wait_quiet(), "stamps": []}
    path = copy_world("mp10", SERVER_DIR, world)
    cmd = [sys.executable, "-I", str(HERE / "bench_mp.py"), "--ctl", str(CTL), "--perf", str(PERF), "--bots", str(BOTS),
           "--mode", "dedicated", "--players", "10", "--factories", "3", "--side", "5", "--reps", str(reps),
           "--accept-eula", "--client", "launch", "--prebuilt", "--keep", "--world", world, "--label", label,
           "--game", str(game), "--server-dir", str(SERVER_DIR), "--client-cwd", str(GAME_DIR),
           "--client-home", str(HOME), "--resources", str(RES), "--out", str(out),
           "--server-env", "KUBACHE_CREATE_PROBE=1", "--server-env", f"CREATE_DEBUG_LOG={logname}",
           "--server-env", f"KUBACHE_FACTORY={mode}",
           "--note", f"factory stand {label}: KUBACHE_FACTORY={mode}, template mp10, server KUBACHE_CREATE_PROBE=1"]
    if ledger:
        cmd += ["--server-env", "KUBACHE_FACTORY_LEDGER=1"]
    env = game_env(mode, ledger, probe=False)  # the primary client runs the same core as the server
    watch = Watch()
    tail = Tail(logpath)
    try:
        log(" ".join(cmd))
        p = subprocess.Popen(cmd, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env)
        for line in p.stdout:
            rec["stamps"].append((time.time(), line.rstrip("\n")))
            print("  " + line.rstrip(), flush=True)
        rec["rc"] = p.wait()
    finally:
        wait_exit()
        watch.stop()
        tail.close()
        if not keep:
            drop_world(path)
    rec["probe_lines"] = tail.lines
    reps_at = [w for w, ln in rec["stamps"] if ln.startswith("rep ")]
    if reps_at:
        rec["windows"] = {"mp": watch.window(reps_at[0] - 22, reps_at[-1])}
    (out / "driver.json").write_text(json.dumps(rec, indent=1), encoding="utf-8")
    log("run", label, "rc", rec["rc"], "windows", rec.get("windows"))
    return out


# --- figures of a run -------------------------------------------------------------------------------------

def figures(run_dir):
    """Per phase of a run: the client's and the server's figures, the belt time and belt traffic."""
    run_dir = Path(run_dir)
    rec = json.loads((run_dir / "driver.json").read_text(encoding="utf-8"))
    reps = probe_reports(rec.get("probe_lines", []))
    res = {"label": rec["label"], "scene": rec["scene"], "mode": rec.get("mode"), "exe": rec.get("exe"),
           "exe_mtime": rec.get("exe_mtime"), "phases": {}}
    windows = rec.get("windows", {})
    if rec["scene"] == "probe125":
        for w, line in rec["stamps"]:
            phase, js = line.split(" ", 1)
            client = json.loads(js)
            sel = [r for r in reps if r["end"] - r["ticks"] / 20 >= w - 23 and r["end"] <= w + 0.5]
            t, n = probe_mean(sel)
            bt = belt_time(t, n)
            res["phases"][phase] = {"mspt": client.get("mspt"), "fps": client.get("fps"),
                                    "cpu_ms": client.get("cpu_ms"), "reports": len(sel),
                                    "belt_us": bt["total"], "belt_tick_us": bt["tick"], "belt_send_us": bt["send"],
                                    "belt_save_us": bt["save"], "belt_kib_s": kib_s(belt_bytes_per_tick(n)),
                                    "all_mod_kib_s": kib_s(sum(v for k, v in n.items()
                                                               if k.startswith("net.") and k.endswith(".bytes"))),
                                    "dirty": windows.get(phase, {}).get("dirty")}
    else:
        stamps = [w for w, ln in rec["stamps"] if ln.startswith("rep ")]
        if stamps:
            lo, hi = stamps[0] - 16, stamps[-1] + 0.5
            sel = [r for r in reps if r["end"] - r["ticks"] / 20 >= lo and r["end"] <= hi]
            t, n = probe_mean(sel)
            bt = belt_time(t, n)
            servers = [server_summary(p) for p in sorted(Path(run_dir).rglob("rep*.server.txt"))]
            med = lambda k: st.median([s[k] for s in servers if s.get(k) is not None]) if any(s.get(k) is not None for s in servers) else None  # noqa: E731
            res["phases"]["mp"] = {"mspt": med("mspt"), "p95": med("p95"), "player_p50_kib_s": med("player_p50_kib_s"),
                                   "player_max_kib_s": med("player_max_kib_s"), "reports": len(sel),
                                   "belt_us": bt["total"], "belt_tick_us": bt["tick"], "belt_send_us": bt["send"],
                                   "belt_save_us": bt["save"],
                                   # every player sees one factory: belt bytes over all players / 10
                                   "belt_kib_s_per_player": kib_s(belt_bytes_per_tick(n)) / 10,
                                   "dirty": windows.get("mp", {}).get("dirty")}
    return res


COLUMNS = {
    "probe125": ["mspt", "belt_us", "belt_tick_us", "belt_send_us", "belt_save_us", "belt_kib_s", "all_mod_kib_s",
                 "fps", "cpu_ms"],
    "mp10": ["mspt", "p95", "belt_us", "belt_tick_us", "belt_send_us", "belt_save_us", "belt_kib_s_per_player",
             "player_p50_kib_s", "player_max_kib_s"],
}


def aggregate(dirs):
    """{phase: {column: (median, min, max, n)}} over the runs' clean windows (dirty ones are left out
    unless every window is dirty)."""
    figs = [figures(d) for d in dirs]
    scene = figs[0]["scene"]
    out = {}
    for phase in sorted({p for f in figs for p in f["phases"]}):
        rows = [f["phases"][phase] for f in figs if phase in f["phases"]]
        clean = [r for r in rows if not r.get("dirty")] or rows
        out[phase] = {"runs": len(clean), "dirty_left_out": len(rows) - len(clean)}
        for c in COLUMNS[scene]:
            vals = [r[c] for r in clean if r.get(c) is not None]
            if vals:
                out[phase][c] = (st.median(vals), min(vals), max(vals), len(vals))
    return scene, figs, out


def fmt(v):
    return "—" if v is None else (f"{v:.0f}" if abs(v) >= 100 else f"{v:.2f}" if abs(v) < 10 else f"{v:.1f}")


def table(dirs, ref=None, title=""):
    scene, figs, agg = aggregate(dirs)
    md = [f"# Factory stand: {title or scene}", "",
          f"Runs: {', '.join(f['label'] for f in figs)}; exe {figs[0]['exe']} (built {figs[0]['exe_mtime']}), "
          f"KUBACHE_FACTORY={figs[0]['mode']}", "",
          "Median over clean runs, min–max in brackets. Belt time = lines' tick + their share of saving + their "
          "sending, µs per server tick (spec §6).", ""]
    ref_agg = aggregate(ref)[2] if ref else None
    for phase, cols in agg.items():
        md += [f"## {phase} ({cols['runs']} runs" + (f", {cols['dirty_left_out']} dirty left out" if cols["dirty_left_out"] else "") + ")", "",
               "| figure | this | " + ("reference | ratio ref/this |" if ref_agg else ""),
               "|---|---|" + ("---|---|" if ref_agg else "")]
        for c in COLUMNS[scene]:
            if c not in cols:
                continue
            m, lo, hi, _ = cols[c]
            row = f"| {c} | {fmt(m)} ({fmt(lo)}–{fmt(hi)}) |"
            if ref_agg and phase in ref_agg and c in ref_agg[phase]:
                rm, rlo, rhi, _ = ref_agg[phase][c]
                ratio = rm / m if m else float("inf")
                row += f" {fmt(rm)} ({fmt(rlo)}–{fmt(rhi)}) | {ratio:.2f} |"
            elif ref_agg:
                row += " — | — |"
            md.append(row)
        md.append("")
    if ref_agg:
        md += ["## Spec §6 thresholds", ""]
        checks = [("belt time, loaded belts", "loaded" if scene == "probe125" else "mp", "belt_us"),
                  ("belt traffic per player", "loaded" if scene == "probe125" else "mp",
                   "belt_kib_s" if scene == "probe125" else "belt_kib_s_per_player")]
        for name, phase, c in checks:
            try:
                ratio = ref_agg[phase][c][0] / agg[phase][c][0] if agg[phase][c][0] else float("inf")
                md.append(f"- {name}: {ratio:.2f}x lower than the reference: "
                          f"{'PASS' if ratio >= THRESHOLD else 'FAIL'} (threshold {THRESHOLD:.0f}x)")
            except KeyError:
                md.append(f"- {name}: no figure")
        md.append("")
    return "\n".join(md)


# --- conservation (old core against new) ------------------------------------------------------------------

def run_ledger(game, mode, label, keep=False):
    """The conservation scenes on a copy of the ledger template, in one mode: every scene's events, the
    drain, then the count of every item in every scene."""
    import stand_scenes as sc
    meta = template_meta("ledger")
    world = f"stand-{label}"
    logname = f"stand-{label}.log"
    logpath = GAME_DIR / "sunrise-mod-data/create" / logname
    if logpath.exists():
        logpath.unlink()
    ledger = mode == "new"
    env = game_env(mode, ledger, logname)
    path = copy_world("ledger", SAVES, world)
    tail = Tail(logpath)
    ctl = None
    res = {"mode": mode, **exe_info(game)}
    try:
        def relaunch():
            nonlocal ctl
            quit_game(ctl)
            ctl = launch_sp(game, world, env)
            return ctl
        ctl = launch_sp(game, world, env)
        res.update(sc.run_all(ctl, meta, relaunch))
    finally:
        if ctl:
            quit_game(ctl)
        tail.close()
        if not keep:
            drop_world(path)
    res["ledger_lines"] = [ln for _, ln in tail.lines if "ledger" in ln.lower()]
    res["ledger_errors"] = [ln for ln in res["ledger_lines"] if re.search(r"mismatch|discrepan|violat|broken", ln, re.I)]
    return res


def ledger_compare(old, new, seeded):
    """Lines of the comparison: per scene and item, old total, new total, seeded."""
    md, bad = [], 0
    for scene in sorted(set(old["totals"]) | set(new["totals"])):
        o, n, s = old["totals"].get(scene, {}), new["totals"].get(scene, {}), seeded.get(scene, {})
        for item in sorted(set(o) | set(n) | set(s)):
            ok = o.get(item, 0) == n.get(item, 0)
            bad += not ok
            md.append(f"| {scene} | {item} | {s.get(item, '—')} | {o.get(item, 0)} | {n.get(item, 0)} | "
                      f"{'ok' if ok else 'DIFFERS'} |")
    return bad, md


# --- the command line -------------------------------------------------------------------------------------

def locked(label, fn, mode, game=False):
    """Under the bench lock: figures (run, ab) measure alone; building a template or the ledger check uses
    the game without figures, beside builds (tools/benchlock.py)."""
    from benchlock import bench_lock
    with bench_lock(label, mode=mode, game=game):
        return fn()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    t = sub.add_parser("template", help="build a template world")
    t.add_argument("name", choices=["probe125", "mp10", "ledger"])
    t.add_argument("--game", required=True)
    sub.add_parser("list", help="the templates")
    r = sub.add_parser("run", help="one run on a fresh copy of a template")
    r.add_argument("scene", choices=["probe125", "mp10"])
    r.add_argument("--game", required=True)
    r.add_argument("--mode", choices=["old", "new"], required=True)
    r.add_argument("--ledger", action="store_true", help="KUBACHE_FACTORY_LEDGER=1")
    r.add_argument("--label", required=True)
    r.add_argument("--keep", action="store_true", help="keep the world copy")
    a = sub.add_parser("ab", help="N runs of one exe and mode, a table and the comparison with --ref")
    a.add_argument("scene", choices=["probe125", "mp10"])
    a.add_argument("--game", required=True)
    a.add_argument("--mode", choices=["old", "new"], required=True)
    a.add_argument("--runs", type=int, default=3)
    a.add_argument("--label", required=True)
    a.add_argument("--ref", nargs="*", default=[], help="run folders of the reference (the baseline)")
    tb = sub.add_parser("table", help="the table of run folders (and the comparison with --ref)")
    tb.add_argument("dirs", nargs="+")
    tb.add_argument("--ref", nargs="*", default=[])
    tb.add_argument("--title", default="")
    lg = sub.add_parser("ledger", help="the conservation scenes in old and in new; totals compared")
    lg.add_argument("--game", required=True, help="the exe run with KUBACHE_FACTORY=new")
    lg.add_argument("--old-game", help="the exe run with KUBACHE_FACTORY=old (default: --game)")
    lg.add_argument("--label", required=True)
    lg.add_argument("--only", choices=["old", "new"], help="run one mode only")
    lg.add_argument("--keep", action="store_true")
    args = ap.parse_args()
    os.environ.setdefault("SUNRISE_HOME", str(HOME))
    # MSPT/FPS come from the release build only: the fast profile (<target>/fast) has no whole-program LTO.
    if args.cmd in ("run", "ab") and Path(args.game).resolve().parent.name == "fast":
        sys.exit(f"{args.game} is a fast-profile build: measure on release (cargo build --release -p kubache)")

    if args.cmd == "list":
        for d in sorted(TEMPLATES.glob("*/meta.json")):
            m = json.loads(d.read_text(encoding="utf-8"))
            print(f"{m['name']:10} made {m['made']} by {m['exe']} ({m['exe_mtime']}) heads {m['heads']}")
        return
    if args.cmd == "template":
        fn = {"probe125": template_probe, "mp10": template_mp, "ledger": template_ledger}[args.name]
        return locked(f"factory_stand template {args.name}", lambda: fn(args.game), mode="shared", game=True)
    if args.cmd == "run":
        fn = run_probe if args.scene == "probe125" else run_mp
        out = locked(f"factory_stand run {args.label}", lambda: fn(args.game, args.mode, args.label, args.ledger, args.keep),
                     mode="measure")
        print(table([out]))
        return
    if args.cmd == "ab":
        fn = run_probe if args.scene == "probe125" else run_mp

        def all_runs():
            return [fn(args.game, args.mode, f"{args.label}-r{i + 1}") for i in range(args.runs)]
        dirs = locked(f"factory_stand ab {args.label}", all_runs, mode="measure")
        text = table(dirs, args.ref or None, title=f"{args.label} ({args.scene}, {args.mode})")
        (OUT / f"{args.label}-summary.md").write_text(text, encoding="utf-8")
        print(text)
        return
    if args.cmd == "table":
        print(table(args.dirs, args.ref or None, args.title))
        return
    if args.cmd == "ledger":
        import stand_scenes as sc
        if (OUT / args.label).exists():
            sys.exit(f"{OUT / args.label} exists: pick a new label")

        def both():
            res = {}
            if args.only != "new":
                res["old"] = run_ledger(args.old_game or args.game, "old", f"{args.label}-old", args.keep)
            if args.only != "old":
                res["new"] = run_ledger(args.game, "new", f"{args.label}-new", args.keep)
            return res
        res = locked(f"factory_stand ledger {args.label}", both, mode="shared", game=True)
        out = new_out(args.label)
        (out / "ledger.json").write_text(json.dumps(res, indent=1), encoding="utf-8")
        seeded = sc.seeded_totals(template_meta("ledger"))
        md = [f"# Conservation: {args.label}", ""]
        for mode, r in res.items():
            md.append(f"- {mode}: {r['exe']} ({r['exe_mtime']}); ledger errors in the log: {len(r['ledger_errors'])}; "
                      f"scene problems: {r.get('problems') or 'none'}")
        if "old" in res and "new" in res:
            bad, rows = ledger_compare(res["old"], res["new"], seeded)
            md += ["", f"Items whose totals differ: {bad}", "",
                   "| scene | item | seeded | old | new | |", "|---|---|---|---|---|---|", *rows]
        else:
            r = next(iter(res.values()))
            md += ["", "| scene | item | seeded | total |", "|---|---|---|---|"]
            for scene, items in sorted(r["totals"].items()):
                for item, c in sorted(items.items()):
                    md.append(f"| {scene} | {item} | {seeded.get(scene, {}).get(item, '—')} | {c} |")
        (out / "summary.md").write_text("\n".join(md) + "\n", encoding="utf-8")
        print("\n".join(md))


if __name__ == "__main__":
    main()
