#!/usr/bin/env python3
"""SIM-S0 stand: megafactory and railway templates, measured runs on a headless dedicated server.

Plan: docs/create-port/sim-01-vision.md (branch factory/sim-01), section 6, S0. Results and how to read
them: docs/create-port/sim-s0-baseline.md.

    python tools/sim_stand.py template mega --game <kubache.exe> --bin <dir with sunrise-ctl/-perf/-bots>
    python tools/sim_stand.py template rails --game <exe> --bin <dir>
    python tools/sim_stand.py verify mega --game <exe> --bin <dir>       # one copy, chests after 60 s
    python tools/sim_stand.py run <scene> --game <exe> --bin <dir> --label L [--probe] [--reps 3]
    python tools/sim_stand.py suite <scene>... --prefix P --game <exe> --bin <dir> [--probe]   # one lock
    python tools/sim_stand.py table <run dir>...
    python tools/sim_stand.py families <run dir>                         # probe shares by family

Scenes (every one on a fresh copy of its template, in .local/bench-server/ of the main checkout):
  mega-p1, mega-p3, mega-p5   N megafactories, one bot (sunrise-bots, a real protocol client) standing in
                              the middle of each; the others are not loaded
  mega-f0, -f1, -f3, -f5      N megafactories held by `/forceload` (FORCED tickets, level 31: everything
                              in them ticks), no player anywhere (pause-when-empty-seconds=0)
  mega-unload                 one bot at factory 0, then it goes to a parking spot 2048 blocks away (the
                              factory's columns unload), then comes back (they load): the capture covers both
  rails-20, rails-all         the railway template (tools/sim_rails.py): a window with every train
                              standing at home, then 20 (or all) trains sent to their far stations and
                              the windows; the home stations held by `/forceload`, no player
  rails-save                  rails-all, with `save-all` in the middle of a window (the railway's encode)
  rails-loaded                rails-all with the whole network held by `/forceload` too: the trains stay
                              loaded entities while they run (in rails-all they leave the home box and
                              run on the track graph only); rails-loaded-20 sends 20 of them
  rails-watch                 rails-loaded with one bot over the middle of the network, where the
                              trains pass (the first window after `go` has them in its view)

Every run takes the machine lock (tools/benchlock.py, measure) for its whole length, waits for a quiet
machine, captures `--reps` windows of `--seconds` with the server's console (`sunrise-report S`), reads them
with `sunrise-perf summary`, samples the server's RSS, and with `--probe` keeps the mod's probe lines
(KUBACHE_CREATE_PROBE=1; it adds a little to MSPT, +3 % on mega-f5: read its shares, not its absolute
times).
"""
import argparse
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
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(HERE))
import bench_gears as bg  # noqa: E402
import bench_mp as mp  # noqa: E402
import factory_stand as fs  # noqa: E402
import sim_rails  # noqa: E402
import sim_scene as sc  # noqa: E402

OUT = ROOT / "bench-results" / "sim-s0"
SERVER_DIR = fs.LOCAL / "bench-server"
PORT = 25581
VIEW = 10
PARK = (sc.ORIGIN_X - 2048, sc.ORIGIN_Z)   # a spot the template has generated, far from every copy
SETTINGS = [
    "gamerule send_command_feedback false",
    "gamerule advance_time false",
    "gamerule advance_weather false",
    "gamerule spawn_mobs false",
    "time set 6000",
    "weather clear",
]
log = fs.log


def tools(bin_dir):
    b = Path(bin_dir)
    t = SimpleNamespace(ctl=b / "sunrise-ctl.exe", perf=b / "sunrise-perf.exe", bots=b / "sunrise-bots.exe")
    if not t.ctl.exists():
        sys.exit(f"no {t.ctl}")
    fs.CTL, fs.PERF, fs.BOTS = t.ctl, t.perf, t.bots
    return t


# --- building ---------------------------------------------------------------------------------------------

def kubache_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq kubache.exe", "/FO", "CSV", "/NH"],
                         capture_output=True, text=True).stdout
    return {int(r.split('","')[1]) for r in out.splitlines() if r.lower().startswith('"kubache.exe"')}


def launch(game, world, env):
    """`fs.launch_sp`, and the pid of the game it started (other fronts' games may run beside it)."""
    before = kubache_pids()
    ctl = fs.launch_sp(game, world, env, creative=True)
    return ctl, kubache_pids() - before


def quit_own(ctl, pids, seconds=180):
    """Quit the game and wait for its own process only."""
    ctl("quit", check=False)
    for _ in range(seconds):
        if not (kubache_pids() & pids):
            return
        time.sleep(1)
    sys.exit(f"the game {sorted(pids)} did not exit after quit")


class Builder:
    """Places blocks through sunrise-ctl, refusing to go on when the game refused one."""

    def __init__(self, ctl):
        self.ctl = ctl
        self.n = 0

    def cmd(self, text, tries=60):
        for _ in range(tries):
            reply = self.ctl("command", text)
            self.n += 1
            if not (isinstance(reply, dict) and reply.get("success") is False):
                return reply
            chat = " ".join(reply.get("chat") or [])
            if "already" in chat or "No blocks were filled" in chat or "No items were found" in chat:
                return reply
            if "loaded" not in chat:
                break
            self.ctl("wait", 10)       # chunks still loading
        raise RuntimeError(f"refused: {text}\n{reply}")

    def setblock(self, x, y, z, block):
        return self.cmd(f"setblock {x} {y} {z} {block}")


def visit(ctl, x, z, y=None, gamemode="spectator"):
    """Go above (x, z) and wait until the client has the chunks around it."""
    y = sc.BASE_Y + 14 if y is None else y
    bg.arrive(ctl, x + 0.5, y, z + 0.5, gamemode=gamemode)
    r = ctl("wait-for", "loaded", "--timeout", "240", check=False)
    if isinstance(r, dict) and r.get("ok") is False:
        log(f"visit {x} {z}: chunks not all loaded after 240 s ({r}); going on")


def lay_belt(b, ctl, x, y, z0, z1):
    """A belt between the shafts at (x, y, z0) and (x, y, z1), as a player lays it: stand west of it on a
    barrier, click both shafts with a belt connector."""
    zm = (z0 + z1) // 2
    b.setblock(x - 1, y - 1, zm, "minecraft:barrier")
    bg.arrive(ctl, x - 0.5, y, zm + 0.5, gamemode="creative")
    for z in (z0, z1):
        r = ctl("interact", x, y, z, "up", check=False)
        if "error" in r:
            sys.exit(f"belt at {x} {y} {z}: {r}")
    b.setblock(x - 1, y - 1, zm, "air")


def build_mega_copy(b, ctl, copy):
    cx, cz = sc.copy_centre(copy)
    visit(ctl, cx, cz)
    t0 = time.time()
    cells = sc.cells(copy)
    for cell in cells:
        for x, y, z, blk in sc.cell_blocks(cell):
            b.setblock(x, y, z, blk)
    ctl.cmd("gamemode creative")
    ctl.cmd("clear @s")
    ctl.cmd("give @s create:belt_connector 64")
    ctl("select", 1)
    for cell in cells:
        for x, y, z0, z1 in sc.cell_belts(cell):
            lay_belt(b, ctl, x, y, z0, z1)
    for cell in cells:
        for x, y, z, blk in sc.cell_machines(cell):
            b.setblock(x, y, z, blk)
    # The bot's spot: a barrier over the middle of the copy.
    b.setblock(cx, sc.BASE_Y + 12, cz, "minecraft:barrier")
    visit(ctl, cx, cz)
    log(f"copy {copy}: {len(cells)} cells, {b.n} commands so far, {time.time() - t0:.0f} s")


def template_mega(game, copies):
    world = f"tpl-sim-mega{copies}-{fs.stamp()}"
    env = fs.game_env("old", False, probe=False)
    ctl, pids = launch(game, world, env)
    b = Builder(ctl)
    try:
        for line in SETTINGS:
            ctl.cmd(line)
        ctl.cmd("kill @e[type=!minecraft:player]")
        ctl.cmd("give @s minecraft:stick 1")
        for copy in range(copies):
            build_mega_copy(b, ctl, copy)
        # Let every copy settle (water, first operations) with the player there, then generate the parking
        # spot, and end at copy 0.
        for copy in range(copies):
            visit(ctl, *sc.copy_centre(copy))
            ctl("wait", 600)
        visit(ctl, *PARK, y=150)
        ctl("wait", 100)
        visit(ctl, *sc.copy_centre(0))
        ctl("wait", 100)
    finally:
        quit_own(ctl, pids)
    fs.write_template(f"sim-mega{copies}", fs.SAVES / world, game,
                      {"kind": "sp", "copies": copies, "census": sc.census(), "commands": b.n})


def chest_items(ctl, x, y, z):
    r = ctl("command", f"data get block {x} {y} {z} Items", check=False)
    text = " ".join(r.get("chat") or []) if isinstance(r, dict) else str(r)
    counts = {}
    for entry in re.findall(r"\{[^{}]*\}", text):
        item = re.search(r'id: "([^"]+)"', entry)
        n = re.search(r"count: (\d+)", entry)
        if item:
            counts[item.group(1)] = counts.get(item.group(1), 0) + (int(n.group(1)) if n else 1)
    return counts, text


def verify_mega(game, seconds=60):
    """Build copy 0's first two cells in a scratch world, let them run, read the chests and the wheels."""
    world = f"sim-verify-{fs.stamp()}"
    env = fs.game_env("old", False, probe=False)
    ctl, pids = launch(game, world, env)
    b = Builder(ctl)
    report = {}
    try:
        for line in SETTINGS:
            ctl.cmd(line)
        ctl.cmd("give @s minecraft:stick 1")
        cells = sc.cells(0)[:2]
        visit(ctl, cells[0].x + 16, cells[0].z)
        for cell in cells:
            for x, y, z, blk in sc.cell_blocks(cell):
                b.setblock(x, y, z, blk)
        ctl.cmd("gamemode creative")
        ctl.cmd("clear @s")
        ctl.cmd("give @s create:belt_connector 64")
        ctl("select", 1)
        for cell in cells:
            for x, y, z0, z1 in sc.cell_belts(cell):
                lay_belt(b, ctl, x, y, z0, z1)
        for cell in cells:
            for x, y, z, blk in sc.cell_machines(cell):
                b.setblock(x, y, z, blk)
        visit(ctl, cells[0].x + 16, cells[0].z, y=sc.BASE_Y + 6)
        ctl("wait", seconds * 20)
        ctl.cmd("gamerule send_command_feedback true")
        c = cells[0]
        H, C = c.bus
        X = c.x
        probes = {
            "wheel": (X, c.y, c.z),
            "small_cog": (X + 1, H, C),
            "press1": (X + sc.PRESS[0], H, C),
            "belt1_start": (X + sc.PRESS[0], H - 2, C - 1),
            "bank_end": (X + sc.BANK[1] - 1, H, C),
            "crusher_a": (X + sc.CRUSH, H, C + sc.CRUSH_SIDE),
            "crusher_b": (X + sc.CRUSH + 2, H, C + sc.CRUSH_SIDE),
            "gearshift": (X + sc.CRUSH + 1, H, C),
            "controller": (X + sc.CRUSH + 1, H, C + sc.CRUSH_SIDE),
            "mixer": (X + sc.MILL + 2, H - 2, C + 2),
            "basin": (X + sc.MILL + 2, H - 4, C + 2),
            "millstone": (X + sc.MILL, H + 1, C),
            "drill": (X + sc.DRILL, H, C - 1),
        }
        c1 = cells[1]
        H1, C1 = c1.bus
        probes.update({
            "cell1_fan": (c1.x + sc.FAN, H1, C1 - 1),
            "cell1_saw": (c1.x + sc.SAWFAN, H1, C1 + 1),
            "cell1_small_cog": (c1.x + 1, H1, C1),
        })
        for name, (x, y, z) in probes.items():
            r = ctl("command", f"data get block {x} {y} {z}", check=False)
            report[name] = " ".join(r.get("chat") or [])[:400] if isinstance(r, dict) else str(r)
        chests = {
            "press1_out": (X + sc.PRESS[0], H - 2, C + 3 if sc.BELT_DIR > 0 else C - 3),
            "press1_in": (X + sc.PRESS[0], H, C - 1 if sc.BELT_DIR > 0 else C + 1),
            "press3_out": (X + sc.PRESS[2], H - 2, C + 3 if sc.BELT_DIR > 0 else C - 3),
            "crusher_out": (X + sc.CRUSH + 1, H - 2, C + sc.CRUSH_SIDE),
            "crusher_in": (X + sc.CRUSH + 1, H + 2, C + sc.CRUSH_SIDE),
            "mill_in": (X + sc.MILL, H + 3, C),
        }
        for i, cl in enumerate(cells):
            hh, cc = cl.bus
            gx = cl.x + sc.CRUSH + 1
            report[f"cell{i}_gearshift_state"] = ctl("block", gx, hh, cc, check=False).get("state")
            r = ctl("command", f"data get block {gx} {hh} {cc + sc.CRUSH_SIDE}", check=False)
            report[f"cell{i}_controller"] = " ".join(r.get("chat") or [])[:300]
            for nm, dx in (("a", sc.CRUSH), ("b", sc.CRUSH + 2)):
                r = ctl("command", f"data get block {cl.x + dx} {hh} {cc + sc.CRUSH_SIDE}", check=False)
                m = re.search(r"Speed: (-?[\d.]+)f", " ".join(r.get("chat") or []))
                report[f"cell{i}_wheel_{nm}"] = m.group(1) if m else None
        for name, (x, y, z) in chests.items():
            report[name], _ = chest_items(ctl, x, y, z)
        ents = ctl("entities", 48, "minecraft:item", check=False)
        report["items_on_ground"] = [(e.get("name") or e.get("type"), [round(v) for v in (e.get("position") or e.get("pos") or [])])
                                     for e in (ents.get("entities") or [])][:40]
        ctl("screenshot", str(OUT / f"verify-{fs.stamp()}.png"), check=False)
    finally:
        quit_own(ctl, pids)
        fs.drop_world(fs.SAVES / world)
    print(json.dumps(report, indent=1, ensure_ascii=False))
    return report


# --- runs -------------------------------------------------------------------------------------------------

def server_args(world, players):
    return SimpleNamespace(
        world=world, seed=1234, port=PORT, players=players, view_distance=VIEW, simulation_distance=VIEW,
        server_dir=str(SERVER_DIR), game=None, resources=str(fs.RES), server_args="", server_env=[],
        accept_eula=True, join_every=1, bot_payload=["create:net"], bot_seconds=3600)


class Rss:
    """The server's RSS once a second."""

    def __init__(self, pid):
        import psutil
        self.p = psutil.Process(pid)
        self.rows = []
        self._stop = threading.Event()
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        while not self._stop.wait(1.0):
            try:
                self.rows.append((time.time(), self.p.memory_info().rss / 2**20))
            except Exception:  # noqa: BLE001
                return

    def window(self, lo, hi):
        v = [r for t, r in self.rows if lo <= t <= hi]
        return {"rss_mb_avg": round(sum(v) / len(v)) if v else None, "rss_mb_max": round(max(v)) if v else None}

    def stop(self):
        self._stop.set()


def capture(server, seconds, label):
    """One `sunrise-report S` window on the console; the .hzperf it wrote."""
    reports = SERVER_DIR / "reports"
    before = set(reports.glob("*.hzperf")) if reports.exists() else set()
    t0 = time.time()
    server.console(f"sunrise-report {seconds}")
    deadline = t0 + seconds + 90
    while time.time() < deadline:
        time.sleep(2)
        new = [p for p in (reports.glob("*.hzperf") if reports.exists() else []) if p not in before]
        if new:
            p = max(new, key=lambda q: q.stat().st_mtime)
            if fs_stable(p) and time.time() > t0 + seconds:
                return p, t0, time.time()
    sys.exit(f"no capture for {label} after {seconds + 90} s; server log tail:\n" + "".join(server.lines[-20:]))


def fs_stable(p, wait=2.0):
    a = p.stat().st_size
    time.sleep(wait)
    return a > 0 and p.stat().st_size == a


def summary(perf, path):
    text = subprocess.run([str(perf), "summary", str(path), "--side", "server"], capture_output=True,
                          text=True, encoding="utf-8", errors="replace").stdout
    return text


def perf_query(perf, path, *args):
    r = subprocess.run([str(perf), "query", *args, str(path), "--side", "server"],
                       capture_output=True, text=True, encoding="utf-8", errors="replace")
    try:
        return json.loads(r.stdout)
    except json.JSONDecodeError:
        return {}


def tick_stats(perf, path):
    """Per-tick figures of the whole window from the capture's health series (one bucket): p50, p95, max."""
    rows = perf_query(perf, path, "series", "h:mspt_p50", "h:mspt_p95", "h:mspt_max", "--every", "600").get("rows", [])
    out = {}
    for r in rows:
        v = r.get("values") or []
        out["tick_" + r["field"].split("_")[-1]] = round(v[0], 2) if len(v) == 1 else None
    return out


def block_entities(perf, path):
    """The world's block entities by type at the window (`query world --by block_entity`)."""
    return {r["name"]: r["count"] for r in perf_query(perf, path, "world", "--by", "block_entity").get("rows", [])}


def run_scene(t, game, scene, label, probe, reps, seconds, warmup, keep):
    template = "sim-rails" if scene.startswith("rails") else "sim-mega5"
    meta = fs.template_meta(template)
    out = OUT / label
    if out.exists():
        sys.exit(f"{out} exists: pick a new label")
    out.mkdir(parents=True)
    if fs.kubache_running():
        sys.exit("kubache.exe is already running")
    world = f"stand-{label}"
    logname = f"stand-{label}.log"
    logpath = SERVER_DIR / "sunrise-mod-data/create" / logname
    if logpath.exists():
        logpath.unlink()
    n = int(scene[-1]) if scene[-1].isdigit() else 1
    players = n if scene.startswith("mega-p") else (1 if scene in ("mega-unload", "rails-watch") else 0)
    loaded = scene.startswith("rails-loaded") or scene == "rails-watch"
    rec = {"label": label, "scene": scene, "probe": probe, "template": meta.get("made"), **fs.exe_info(game),
           "heads": fs.heads(), "quiet_before": fs.wait_quiet(), "reps": []}
    path = fs.copy_world(template, SERVER_DIR, world)
    args = server_args(world, max(players, 1))
    args.game = str(game)
    args.server_env = ["KUBACHE_FACTORY=new"] + (["KUBACHE_CREATE_PROBE=1", f"CREATE_DEBUG_LOG={logname}"]
                                                 if probe else [])
    server = mp.Server(args, out)
    server.prepare()
    watch = fs.Watch()
    tail = fs.Tail(logpath) if probe else None
    bots = rss = None
    try:
        t0 = time.time()
        server.start(timeout=300)
        rec["server_start_s"] = round(time.time() - t0, 1)
        rss = Rss(server.proc.pid)
        for line in SETTINGS:
            server.console(line)
        if scene.startswith("mega-f"):
            for copy in range(n):
                x0, _, z0, x1, _, z1 = sc.copy_box(copy)
                server.console(f"forceload add {x0} {z0} {x1} {z1}")
        elif scene.startswith("rails"):
            boxes = meta.get("forceload", []) + (sim_rails.track_boxes() if loaded else [])
            for x0, z0, x1, z1 in boxes:
                server.console(f"forceload add {x0} {z0} {x1} {z1}")
        if players:
            bots = mp.Bots(str(t.bots), f"127.0.0.1:{PORT}", players, args, out)
            bots.start()
            bots.wait_online(players, timeout=120)
            for i in range(players):
                cx, cz = sc.copy_centre(i)
                y = sc.BASE_Y + 13
                if scene == "rails-watch":  # over the middle of the network, where the trains pass
                    cx, y, cz = sim_rails.RX0 + sim_rails.LENGTH // 2, sim_rails.Y + 20, sim_rails.line_z(sim_rails.LINES // 2)
                server.console(f"gamemode creative {mp.BOT_PREFIX}{i}")
                server.console(f"tp {mp.BOT_PREFIX}{i} {cx + 0.5} {y} {cz + 0.5}")
        log(f"{label}: warmup {warmup} s")
        time.sleep(warmup)

        def one(name):
            p, a, z = capture(server, seconds, name)
            fig = capture_fig(t, out, name, p, rss, watch, a, z)
            rec["reps"].append(fig)
            return fig

        if scene == "mega-unload":
            one("steady")
            # Leave: the bot goes to the parking spot while a window runs; then back while another runs.
            server.console(f"sunrise-report {seconds * 2}")
            time.sleep(3)
            server.console(f"tp {mp.BOT_PREFIX}0 {PARK[0] + 0.5} 150 {PARK[1] + 0.5}")
            rec["left_at"] = time.time()
            time.sleep(seconds * 2 + 10)
            leave = newest_capture(rec["left_at"] - 5)
            rec["reps"].append(capture_fig(t, out, "leave", leave, rss, watch, rec["left_at"] - 3, rec["left_at"] + seconds * 2))
            server.console(f"sunrise-report {seconds * 2}")
            time.sleep(3)
            cx, cz = sc.copy_centre(0)
            server.console(f"tp {mp.BOT_PREFIX}0 {cx + 0.5} {sc.BASE_Y + 13} {cz + 0.5}")
            rec["back_at"] = time.time()
            time.sleep(seconds * 2 + 10)
            back = newest_capture(rec["back_at"] - 5)
            rec["reps"].append(capture_fig(t, out, "back", back, rss, watch, rec["back_at"] - 3, rec["back_at"] + seconds * 2))
        elif scene.startswith("rails"):
            one("idle")  # every train standing at its home station
            n_go = int(scene.rsplit("-", 1)[1]) if scene[-1].isdigit() else len(meta["go"])
            for x, y, z, name in meta["go"][:n_go]:
                server.console(f"create_debug station {x} {y} {z} go {name}")
            rec["sent_go"] = n_go
            time.sleep(30)
            server.console("create_debug station 0 0 0 trains")
            time.sleep(2)
            rec["trains_after_go"] = [ln.strip() for ln in server.lines[-40:] if "train " in ln][-3:]
            if scene == "rails-save":
                one("moving")
                server.console(f"sunrise-report {seconds}")
                time.sleep(seconds / 2)
                server.console("save-all")
                rec["save_at"] = time.time()
                time.sleep(seconds / 2 + 10)
                rec["reps"].append(capture_fig(t, out, "save", newest_capture(rec["save_at"] - seconds), rss, watch,
                                              rec["save_at"] - seconds / 2, rec["save_at"] + seconds / 2))
            else:
                for r in range(reps):
                    one(f"rep{r}")
        else:
            for r in range(reps):
                one(f"rep{r}")
    finally:
        if bots:
            bots.kill()
        if rss:
            rss.stop()
        t1 = time.time()
        server.stop(timeout=180)
        rec["server_stop_s"] = round(time.time() - t1, 1)
        watch.stop()
        if tail:
            tail.close()
        fs.wait_exit()
        if not keep:
            fs.drop_world(path)
    if tail:
        rec["probe_lines"] = tail.lines
    (out / "driver.json").write_text(json.dumps(rec, indent=1), encoding="utf-8")
    log("run", label, "done")
    return out


def newest_capture(since):
    reports = SERVER_DIR / "reports"
    for _ in range(60):
        found = [p for p in reports.glob("*.hzperf") if p.stat().st_mtime >= since]
        if found:
            p = max(found, key=lambda q: q.stat().st_mtime)
            if fs_stable(p):
                return p
        time.sleep(2)
    sys.exit("no capture written")


def capture_fig(t, out, name, p, rss, watch, a=None, z=None):
    text = summary(t.perf, p)
    (out / f"{name}.server.txt").write_text(text, encoding="utf-8")
    worst = subprocess.run([str(t.perf), "query", "ticks", str(p), "--worst", "8", "--side", "server"],
                           capture_output=True, text=True, encoding="utf-8", errors="replace").stdout
    (out / f"{name}.worst.txt").write_text(worst, encoding="utf-8")
    fig = mp.parse_server_summary(text)
    fig.update(tick_stats(t.perf, p))
    fig["block_entities"] = block_entities(t.perf, p)
    fig.update({"name": name, "capture": str(p)})
    if a is None:
        z = p.stat().st_mtime
        a = z - 2 * 60
    fig.update(rss.window(a, z))
    fig.update({"start": a, "end": z, "window": watch.window(a, z)})
    log(name, json.dumps({k: v for k, v in fig.items() if k not in ("capture", "block_entities", "window")}))
    return fig


# --- figures ----------------------------------------------------------------------------------------------

def probe_shares(rec):
    """Mean probe report over the run: the mod's post tick by family (µs/tick with the probe on)."""
    reps = fs.probe_reports(rec.get("probe_lines", []))
    if len(reps) > 1:
        reps = reps[1:]  # the first report covers the load
    if not reps:
        return {}
    t, n = fs.probe_mean(reps)
    return {"t": t, "n": n, "reports": len(reps)}


def families(t):
    """The mod's tick by family from a mean probe report (µs/tick with the probe on): one row per
    subsystem (`create::glue::...::Name`, whole level ticks; their sum is the mod's post tick) and,
    inside them, the block-entity walk's parts (`transport.*`) and the belt core (`factory`)."""
    subs = {k.rsplit("::", 1)[-1]: v for k, v in t.items() if k.startswith("create::glue::")}
    walk = {"walk:" + k.split(".", 1)[1]: v for k, v in t.items() if k.startswith("transport.")}
    total = sum(subs.values()) + t.get("factory", 0)
    rows = sorted(subs.items(), key=lambda kv: -kv[1])
    return {"total_us": round(total, 1),
            "subsystems": [(k, round(v, 1), round(v / total * 100, 1) if total else 0) for k, v in rows],
            "factory_us": round(t.get("factory", 0), 1),
            "walk": sorted(((k, round(v, 1)) for k, v in walk.items()), key=lambda kv: -kv[1])}


def table(dirs):
    rows = []
    for d in dirs:
        rec = json.loads((Path(d) / "driver.json").read_text(encoding="utf-8"))
        reps = [r for r in rec["reps"] if r.get("name", "").startswith("rep")] or rec["reps"]
        mspt = [r.get("mspt_avg") for r in reps if r.get("mspt_avg") is not None]
        p50 = [r.get("tick_p50") for r in reps if r.get("tick_p50") is not None]
        tp95 = [r.get("tick_p95") for r in reps if r.get("tick_p95") is not None]
        p95 = [r.get("mspt_p95_worst_s") for r in reps if r.get("mspt_p95_worst_s") is not None]
        mx = [r.get("mspt_max") for r in reps if r.get("mspt_max") is not None]
        rows.append({
            "label": rec["label"], "scene": rec["scene"], "probe": rec["probe"],
            "mspt": round(st.median(mspt), 1) if mspt else None,
            "mspt_spread_pct": round((max(mspt) - min(mspt)) / st.median(mspt) * 100, 1) if len(mspt) > 1 else None,
            "p50": round(st.median(p50), 1) if p50 else None,
            "p95_tick": round(st.median(tp95), 1) if tp95 else None,
            "p95_worst_s": round(st.median(p95), 1) if p95 else None, "max": max(mx) if mx else None,
            "rss_mb": max((r.get("rss_mb_max") or 0) for r in reps) or None,
            "chunks": reps[0].get("chunks"), "players": reps[0].get("players"),
            "net_out_kib_s": reps[0].get("net_out_kib_s"),
            "player_p50_kib_s": reps[0].get("player_out_p50_kib_s"),
            "start_s": rec.get("server_start_s"), "stop_s": rec.get("server_stop_s"),
            "dirty": any((r.get("window") or {}).get("dirty") for r in reps),
        })
    keys = list(rows[0]) if rows else []
    md = ["| " + " | ".join(keys) + " |", "|" + "---|" * len(keys)]
    for r in rows:
        md.append("| " + " | ".join("" if r[k] is None else str(r[k]) for k in keys) + " |")
    return "\n".join(md)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    tp = sub.add_parser("template")
    tp.add_argument("name", choices=["mega", "rails"])
    tp.add_argument("--copies", type=int, default=5)
    v = sub.add_parser("verify")
    v.add_argument("name", choices=["mega"])
    v.add_argument("--seconds", type=int, default=60)
    r = sub.add_parser("run")
    r.add_argument("scene", choices=["mega-p1", "mega-p3", "mega-p5", "mega-f0", "mega-f1", "mega-f3", "mega-f5",
                                     "mega-unload", "rails-20", "rails-all", "rails-save", "rails-loaded", "rails-loaded-20",
                                     "rails-watch"])
    r.add_argument("--label", required=True)
    r.add_argument("--probe", action="store_true")
    r.add_argument("--reps", type=int, default=3)
    r.add_argument("--seconds", type=int, default=10)
    r.add_argument("--warmup", type=int, default=90, help="seconds after the server is up, before the windows")
    r.add_argument("--keep", action="store_true")
    for p in (tp, v, r):
        p.add_argument("--game", required=True)
        p.add_argument("--bin", required=True, help="folder with sunrise-ctl.exe, sunrise-perf.exe, sunrise-bots.exe")
    su = sub.add_parser("suite", help="several scenes one after another under one measure lock")
    su.add_argument("scenes", nargs="+", choices=r._actions[1].choices)
    su.add_argument("--prefix", required=True, help="labels are PREFIX-SCENE (and -probe)")
    su.add_argument("--probe", action="store_true")
    su.add_argument("--reps", type=int, default=3)
    su.add_argument("--seconds", type=int, default=10)
    su.add_argument("--warmup", type=int, default=90)
    su.add_argument("--game", required=True)
    su.add_argument("--bin", required=True)
    tb = sub.add_parser("table")
    tb.add_argument("dirs", nargs="+")
    fm = sub.add_parser("families", help="the mod's tick by family, from a run with --probe")
    fm.add_argument("dir")
    args = ap.parse_args()
    os.environ.setdefault("SUNRISE_HOME", str(fs.HOME))
    # Every game this stand starts answers on its own control socket (sunrise-ctl reads the same variable).
    OUT.mkdir(parents=True, exist_ok=True)
    os.environ.setdefault("SUNRISE_CONTROL", str(OUT / f"ctl-{fs.stamp()}.sock"))
    if args.cmd == "table":
        print(table(args.dirs))
        return
    if args.cmd == "families":
        rec = json.loads((Path(args.dir) / "driver.json").read_text(encoding="utf-8"))
        ps = probe_shares(rec)
        if not ps:
            sys.exit("no probe reports in this run")
        f = families(ps["t"])
        print(f"probe reports: {ps['reports']}; mod post tick {f['total_us']} us/tick (probe on), "
              f"factory {f['factory_us']}")
        print("| family | us/tick | share |\n|---|---|---|")
        for k, v, sh in f["subsystems"][:12]:
            print(f"| {k} | {v} | {sh} % |")
        print("\n| walk part (inside Logistics) | us/tick |\n|---|---|")
        for k, v in f["walk"][:12]:
            print(f"| {k} | {v} |")
        counts = {k: round(v, 1) for k, v in ps["n"].items() if k.startswith("engine.") or "walk" in k}
        print("\ncounters:", json.dumps(dict(sorted(counts.items())), ensure_ascii=False))
        return
    t = tools(args.bin)
    if args.cmd in ("run", "suite") and not (t.perf.exists() and t.bots.exists()):
        sys.exit(f"a run needs {t.perf} and {t.bots}")
    game = Path(args.game).resolve()
    if args.cmd in ("run", "suite") and game.parent.name == "fast":
        sys.exit("measure on release")
    if args.cmd == "template":
        if args.name == "mega":
            fs.locked("sim_stand template mega", lambda: template_mega(game, args.copies), mode="shared", game=True)
        else:

            fs.locked("sim_stand template rails", lambda: sim_rails.template(game), mode="shared", game=True)
        return
    if args.cmd == "verify":
        fs.locked("sim_stand verify", lambda: verify_mega(game, args.seconds), mode="shared", game=True)
        return
    if args.cmd == "suite":
        def suite():
            outs = []
            for scene in args.scenes:
                label = f"{args.prefix}-{scene}" + ("-probe" if args.probe else "")
                outs.append(run_scene(t, game, scene, label, args.probe, args.reps, args.seconds, args.warmup, False))
                print(table(outs), flush=True)
            return outs
        outs = fs.locked(f"sim_stand suite {args.prefix}", suite, mode="measure")
        print(table(outs))
        return
    out = fs.locked(f"sim_stand run {args.label}", lambda: run_scene(
        t, game, args.scene, args.label, args.probe, args.reps, args.seconds, args.warmup, args.keep), mode="measure")
    print(table([out]))


if __name__ == "__main__":
    main()
