#!/usr/bin/env python3
"""Multiplayer bench: 1-3 Create factories far apart, N players spread among them; server MSPT,
server traffic per player and the primary client's FPS.

The MVP target is one server, at most 10 players and 2-3 independent active factories, with server
MSPT <= 25 and traffic <= 100 KiB/s per player. This puts that load on the machine's one game:

  * the primary client is the game sunrise-ctl drives (its FPS is measured, as in bench_gears.py);
  * the other N-1 players are `sunrise-bots` (core/crates/sunrise-bots): real protocol clients, offline
    login, `--brand sunrise` so they pass the Create server's mod-list check. They render nothing, so the
    machine pays little for them, while the server does for each what it does for a real player: tracks
    it, keeps its chunks loaded and simulated, and sends it every chunk, entity and block entity update.
    They use `--behaviour stand`: they stay where the server teleports them;
  * every factory is bench_gears.py's factory scene (a k x k x k grid of production modules), built with
    bench_gears.factory_build at origins `--spacing` blocks apart, so their view areas do not overlap
    (independent factories). Player 0 (the primary) stands at factory 0, the bots round-robin over
    factories 1, 2, ..., 0. A factory with no player near it unloads and stops, so N >= factories.

Two server modes:
  lan        (default) the running single-player world opens to LAN (`sunrise-ctl lan open`); the bots
             join it. The integrated server is the server: one game process. The LAN hub admits at most
             8 players, the host included, so N <= 8. The host must not be signed in (a signed-in LAN
             world is online-mode and refuses the bots); a game started by `sunrise-ctl launch --game`
             without a launcher session is offline.
  dedicated  `kubache.exe --dedicated` runs headless in --server-dir (server.properties written by this
             script, offline, creative); the primary client joins it (launched with --client launch, or an
             already running game on the title screen with --client attach), the bots join it. Two game
             processes; matches the MVP's real topology and has no 8-player cap. It needs --accept-eula
             (the server refuses to start until eula.txt says eula=true: only pass it if the owner agreed
             to Minecraft's EULA).

Each repetition overlaps a server capture (`sunrise-ctl profile [server] start --seconds S`, read with
sunrise-perf summary --side server: MSPT avg / worst-second p95 / max, net out total and per player p50 /
p95 / max) with a client `bench S raw` (FPS). The bots' own report (bytes in per bot over their whole
run, join burst included) is kept as a cross-check.

    python tools/bench_mp.py --dry-run --factories 3 --players 10 --mode dedicated
    python tools/bench_mp.py --ctl core/target/release/sunrise-ctl.exe --factories 2 --side 2 --players 6
    python tools/bench_mp.py --ctl core/target/release/sunrise-ctl.exe --mode dedicated --accept-eula \
        --client launch --factories 3 --side 2 --players 10

Results: bench-results/mp-<mode>-<F>f-<N>p[-label]-<UTC>/: summary.md, results.json, per repetition the
client's raw bench reply and the server summary, the bots' log and report, the dedicated server's log.
The script holds tools/benchlock.py's lock while it uses the game (--no-lock to skip).
"""
import argparse
import contextlib
import datetime as dt
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench_gears as bg  # noqa: E402
from benchlock import bench_lock  # noqa: E402

ROOT = bg.ROOT
RELEASE = ROOT / "core" / "target" / "release"
EXE = ".exe" if os.name == "nt" else ""
BOT_PREFIX = "Bench"
SLOW_NAME = "Slow"  # --slow-kbps: the one bot on a slow link
LAN_MAX_PLAYERS = 8  # sunrise_sim::lan::MAX_PLAYERS, the host included


# --- places -----------------------------------------------------------------------------------------------

@contextlib.contextmanager
def at_origin(x, z):
    """bench_gears places every scene relative to its ORIGIN_X / ORIGIN_Z, read at call time: move them."""
    old = bg.ORIGIN_X, bg.ORIGIN_Z
    bg.ORIGIN_X, bg.ORIGIN_Z = x, z
    try:
        yield
    finally:
        bg.ORIGIN_X, bg.ORIGIN_Z = old


def origins(factories, spacing):
    return [(bg.ORIGIN_X + f * spacing, bg.ORIGIN_Z) for f in range(factories)]


def assignment(players, factories):
    """Factory of each player: 0 for the primary, then round-robin from factory 1."""
    return [0] + [(1 + i) % factories for i in range(players - 1)]


def player_spots(k, count):
    """`count` standing spots near the primary's camera of a k-grid factory (at the current origin):
    a row 2 blocks behind the camera, 2 blocks apart, at the camera's feet height."""
    x, y, z = bg.camera(5 * k)
    return [(x + 2 * (j - (count - 1) / 2), y, z - 2) for j in range(count)]


# --- server capture ---------------------------------------------------------------------------------------

NUM = r"([\d,]+(?:\.\d+)?)"


def _num(s):
    return float(s.replace(",", ""))


def parse_server_summary(text):
    """The figures of `sunrise-perf summary --side server` this bench reports."""
    out = {}
    pats = {
        "tps": rf"TPS {NUM}/",
        "mspt_avg": rf"MSPT avg {NUM}",
        "mspt_p95_worst_s": rf"worst-second p95 {NUM}",
        "mspt_max": rf"MSPT avg .*? max {NUM} ms",
        "ticks_over_50": rf"{NUM} of [\d,]+ ticks over 50 ms",
        "players": rf"{NUM} players",
        "chunks": rf"players · {NUM} chunks",
        "net_out_kib_s": rf"net\s+out {NUM} KiB/s",
        "net_in_kib_s": rf"net\s+out .*? in {NUM} KiB/s",
        "player_out_p50_kib_s": rf"per player out p50 {NUM} KiB/s",
        "player_out_p95_kib_s": rf"per player out .*? p95 {NUM} KiB/s",
        "player_out_max_kib_s": rf"per player out .*? max {NUM} KiB/s",
        "rss_mb": rf"RSS {NUM} MB",
        "cpu_cores": rf"CPU {NUM} cores",
    }
    for key, pat in pats.items():
        # sunrise-perf switches to MiB/s (and GB) above 1024: read either unit.
        alt = pat.replace("KiB/s", "(KiB/s|MiB/s)").replace(" MB", " (MB|GB)")
        m = re.search(alt, text)
        if m:
            v = _num(m.group(1))
            if m.lastindex and m.lastindex >= 2 and m.group(2) in ("MiB/s", "GB"):
                v *= 1024
            out[key] = v
    return out


def find_capture(reply, homes, since):
    """The capture file: the reply's path under a known home, else the newest .hzperf written since
    `since` under the homes (a dedicated server keeps its own in its reports/)."""
    rel = reply.get("path") if isinstance(reply, dict) else None
    if rel:
        for h in homes:
            p = Path(h) / rel
            if p.exists():
                return p
        if Path(rel).is_absolute() and Path(rel).exists():
            return Path(rel)
    found = [p for h in homes if Path(h).exists() for p in Path(h).rglob("*.hzperf")
             if p.stat().st_mtime >= since]
    return max(found, key=lambda p: p.stat().st_mtime) if found else None


def wait_stable(path, timeout=30):
    """Wait until the file stops growing (the capture is written once its window ends)."""
    last, t0 = -1, time.monotonic()
    while time.monotonic() - t0 < timeout:
        size = path.stat().st_size if path.exists() else -1
        if size > 0 and size == last:
            return True
        last = size
        time.sleep(1)
    return False


class Sampler:
    """A process's CPU (in cores) and RSS once a second, seen from the OS (psutil), for the hosting
    estimate: the capture gives averages, this gives the peaks."""

    def __init__(self, pid):
        self.pid, self.samples, self._stop = pid, [], threading.Event()

    def start(self):
        try:
            import psutil
            self.p = psutil.Process(self.pid)
            self.p.cpu_percent(None)
        except Exception as e:  # noqa: BLE001  (no psutil, or the process is gone)
            print(f"  no sampling of pid {self.pid}: {e}", file=sys.stderr)
            return self
        threading.Thread(target=self._run, daemon=True).start()
        return self

    def _run(self):
        while not self._stop.wait(1.0):
            try:
                rss = self.p.memory_info().rss / 2**20
                rss += sum(c.memory_info().rss for c in self.p.children(recursive=True)) / 2**20
                self.samples.append((self.p.cpu_percent(None) / 100, rss))
            except Exception:  # noqa: BLE001
                return

    def stop(self, prefix):
        self._stop.set()
        if not self.samples:
            return {}
        cores = [c for c, _ in self.samples]
        return {f"{prefix}.cores_avg": round(sum(cores) / len(cores), 2), f"{prefix}.cores_peak": round(max(cores), 2),
                f"{prefix}.rss_mb_peak": round(max(r for _, r in self.samples))}


def game_pids(exe_name):
    """Running game processes by executable name, oldest first."""
    try:
        import psutil
    except ImportError:
        return []
    procs = [p for p in psutil.process_iter(["name", "create_time"]) if (p.info["name"] or "").lower() == exe_name.lower()]
    return [p.pid for p in sorted(procs, key=lambda p: p.info["create_time"])]


def measure(ctl, args, homes, side, stem, pids=None):
    """One repetition: a server capture and a client bench over the same `seconds`, with the processes
    in `pids` ({prefix: pid}) sampled meanwhile."""
    seconds = round(args.seconds)
    since = time.time() - 1
    samplers = {k: Sampler(pid).start() for k, pid in (pids or {}).items() if pid}
    start = ["profile"] + ([side] if side else []) + ["start", "--seconds", seconds]
    reply = ctl(*start, check=False)
    bench = ctl("bench", seconds, "raw")
    sampled = {}
    for k, s in samplers.items():
        sampled.update(s.stop(f"proc.{k}"))
    stem.with_suffix(".client.json").write_text(json.dumps(bench, indent=1))
    fig = {f"client.{k}": v for k, v in bg.summarize(bench).items()}
    fig.update(sampled)
    ctl("wait", 60)  # let the capture close its file
    path = None
    for _ in range(15):
        path = find_capture(reply, homes, since)
        if path:
            break
        time.sleep(2)
    if not path or not args.perf:
        print(f"  no server capture: start replied {reply}, sunrise-perf {args.perf}", file=sys.stderr)
        return fig, reply
    wait_stable(path)
    text = subprocess.run([args.perf, "summary", str(path), "--side", "server"],
                          capture_output=True, text=True).stdout
    stem.with_suffix(".server.txt").write_text(text, encoding="utf-8")
    fig.update({f"server.{k}": v for k, v in parse_server_summary(text).items()})
    fig["server.capture"] = str(path)
    return fig, reply


# --- bots -------------------------------------------------------------------------------------------------

class Bots:
    """sunrise-bots in the background: its per-second lines go to a log; `online` follows them."""

    def __init__(self, exe, address, count, args, out, name=BOT_PREFIX, extra=()):
        self.report = out / ("bots-report.json" if name == BOT_PREFIX else f"bots-report-{name}.json")
        self.cmd = [exe, "--server", address, "--bots", str(count), "--behaviour", "stand",
                    "--brand", "sunrise", "--name", name, "--join-every", str(args.join_every),
                    # Create's server requires its channel (payload negotiation); the bots never read it.
                    *[a for p in args.bot_payload for a in ("--payload", p)],
                    "--seconds", str(args.bot_seconds), "--view-distance", str(args.view_distance),
                    "--report", str(self.report), *extra]
        self.name = name
        self.out = out
        self.online = 0
        self.lines = []
        self.proc = None
        self.started = None

    def start(self):
        self.log = open(self.out / ("bots.log" if self.name == BOT_PREFIX else f"bots-{self.name}.log"), "w",
                        encoding="utf-8")
        self.proc = subprocess.Popen(self.cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.started = time.monotonic()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            self.log.write(line)
            self.log.flush()
            self.lines.append(line)
            with contextlib.suppress(ValueError):
                d = json.loads(line)
                if isinstance(d, dict) and isinstance(d.get("online"), int):
                    self.online = d["online"]

    def wait_online(self, count, timeout):
        t0 = time.monotonic()
        while time.monotonic() - t0 < timeout:
            if self.online >= count:
                return
            if self.proc.poll() is not None:
                break
            time.sleep(1)
        tail = "".join(self.lines[-15:])
        if "online mode" in tail:
            sys.exit("the server is in online mode (a signed-in LAN host): bots need an offline server.\n" + tail)
        sys.exit(f"only {self.online} of {count} bots online after {timeout} s:\n{tail}")

    def finish(self, timeout):
        """Wait for the bots' own end (they write their report then), else stop them."""
        if not self.proc:
            return None
        try:
            self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self.proc.terminate()
            with contextlib.suppress(subprocess.TimeoutExpired):
                self.proc.wait(timeout=10)
        wall = time.monotonic() - self.started
        self.log.close()
        report = self.report
        if not report.exists():
            return None
        with contextlib.suppress(ValueError):
            rep = json.loads(report.read_text())
            per = [b.get("bytes_in", 0) for b in rep.get("per_bot", [])]
            key = "bots" if self.name == BOT_PREFIX else f"bots.{self.name}"
            view = rep.get("view_loaded") or {}
            fig = {f"{key}.wall_s": round(wall, 1),
                   f"{key}.bytes_in_total": rep.get("bytes_in"),
                   f"{key}.kib_s_per_bot_lifetime_avg": round(sum(per) / max(len(per), 1) / 1024 / wall, 1) if per else None,
                   f"{key}.kib_s_per_bot_lifetime_max": round(max(per) / 1024 / wall, 1) if per else None,
                   # The view loaded: when the last chunk came (a bot standing still gets no more) and the wire
                   # bytes read by then, the join and the move to its factory included.
                   f"{key}.view_loaded_ms_p50": (view.get("ms") or {}).get("p50_ms"),
                   f"{key}.view_loaded_ms_max": (view.get("ms") or {}).get("max_ms"),
                   f"{key}.view_loaded_mib_p50": round((view.get("bytes") or {}).get("p50", 0) / 2**20, 2),
                   f"{key}.view_loaded_mib_max": round((view.get("bytes") or {}).get("max", 0) / 2**20, 2)}
            lag = rep.get("lag_ms") or {}
            # Delay gained over the run, from the server's time packets: a backlog waiting on the server.
            fig[f"{key}.lag_ms_last_max"] = (lag.get("last") or {}).get("max_ms")
            fig[f"{key}.lag_ms_worst"] = (lag.get("max") or {}).get("max_ms")
            errors = [b.get("error") for b in rep.get("per_bot", []) if b.get("error")]
            if errors:
                fig[f"{key}.errors"] = errors
            return fig
        return None

    def kill(self):
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()


# --- dedicated server -------------------------------------------------------------------------------------

def server_properties(args):
    return {
        "level-name": args.world,
        "level-seed": str(args.seed),
        "gamemode": "creative",
        "force-gamemode": "true",
        "online-mode": "false",
        "enforce-secure-profile": "false",
        "white-list": "false",  # Sunrise writes true into a new server.properties; the bench binds 127.0.0.1
        "server-ip": "127.0.0.1",
        "server-port": str(args.port),
        "max-players": str(args.players + 2),
        "view-distance": str(args.view_distance),
        "simulation-distance": str(args.simulation_distance),
        "spawn-protection": "0",
        "op-permission-level": "4",  # `profile server` needs level 4 (vanilla's default, made explicit)
        "allow-flight": "true",
        "pause-when-empty-seconds": "0",
        "motd": "kubache bench_mp",
    }


class Server:
    """kubache --dedicated in its own folder: console on stdin, log on stdout."""

    def __init__(self, args, out):
        self.args, self.out = args, out
        self.dir = Path(args.server_dir)
        res = ["--resources", str(args.resources)] if args.resources else []
        # Engine options before --dedicated, as sunrise-server orders them; what follows is the dedicated
        # server's own (Main.main's) options, which have no --home: reports/ is under the server folder.
        self.cmd = [str(Path(args.game).resolve())] + res + ["--dedicated", "--nogui", "--port", str(args.port),
                    "--world", args.world] + shlex.split(args.server_args)
        self.env = dict(os.environ, **dict(kv.split("=", 1) for kv in args.server_env))
        self.lines = []
        self.proc = None

    def prepare(self):
        self.dir.mkdir(parents=True, exist_ok=True)
        props = server_properties(self.args)
        (self.dir / "server.properties").write_text("".join(f"{k}={v}\n" for k, v in props.items()))
        eula = self.dir / "eula.txt"
        if self.args.accept_eula:
            eula.write_text("eula=true\n")
        elif not (eula.exists() and "eula=true" in eula.read_text()):
            sys.exit(f"{self.dir / 'eula.txt'} does not say eula=true: pass --accept-eula only if the owner "
                     "agreed to Minecraft's EULA")

    def start(self, timeout=180):
        self.log = open(self.out / "server.log", "w", encoding="utf-8")
        self.proc = subprocess.Popen(self.cmd, cwd=self.dir, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.STDOUT, text=True, env=self.env)
        threading.Thread(target=self._read, daemon=True).start()
        t0 = time.monotonic()
        while time.monotonic() - t0 < timeout:
            if any("Done (" in line for line in self.lines):
                return
            if self.proc.poll() is not None:
                break
            time.sleep(1)
        sys.exit("the dedicated server did not start:\n" + "".join(self.lines[-30:]))

    def _read(self):
        for line in self.proc.stdout:
            self.log.write(line)
            self.log.flush()
            self.lines.append(line)

    def console(self, text):
        self.proc.stdin.write(text + "\n")
        self.proc.stdin.flush()

    def stop(self, timeout=60):
        if not self.proc or self.proc.poll() is not None:
            return
        with contextlib.suppress(OSError):
            self.console("stop")
        try:
            self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        self.log.close()


# --- the bench --------------------------------------------------------------------------------------------

def prepare_client(ctl):
    """The client options bench_gears.py sets before a frame bench (uncapped, never AFK, never paused)."""
    ctl("options-set", "enableVsync", "false")
    ctl("options-set", "maxFps", "260")
    ctl("options-set", "inactivityFpsLimit", "minimized")
    ctl("options-set", "pauseOnLostFocus", "false")
    if any(b.get("label") == "Back to Game" for b in ctl("screen").get("buttons") or []):
        ctl("key", "esc", "tap")


def spots_of(args, places, assign):
    """Player index -> (x, y, z) where it will stand: a row behind its factory's camera."""
    spots = {}
    for f in range(len(places)):
        members = [i for i, a in enumerate(assign) if a == f]
        with at_origin(*places[f]):
            row = player_spots(args.side, len(members))
        spots.update(zip(members, row))
    return spots


def build_factories(ctl, args, places, assign):
    spots = spots_of(args, places, assign)
    for f, (ox, oz) in enumerate(places):
        with at_origin(ox, oz):
            x, y, z = bg.camera(5 * args.side)
            ctl.cmd("gamemode creative")
            bg.arrive(ctl, x, y, z)  # loads the factory's chunks before its first setblock
            ctl("wait-for", "loaded", "--timeout", "120")
            ctl.cmd("kill @e[type=!minecraft:player]")
            # factory_build starts with `clear @s`, which a fresh world's empty inventory refuses.
            ctl.cmd("give @s minecraft:stick 1")
            t0 = time.monotonic()
            bg.factory_build(ctl, args.side)
            # The bots' barriers now, while this factory's chunks are loaded (later they may not be).
            for i in range(1, args.players):
                if assign[i] == f:
                    sx, sy, sz = spots[i]
                    ctl.cmd(f"setblock {int(sx // 1)} {int(sy // 1) - 1} {int(sz // 1)} minecraft:barrier")
            print(f"factory {f} at x {ox} z {oz}: {args.side ** 3} modules in {time.monotonic() - t0:.0f} s",
                  flush=True)


def clear_factories(ctl, args, places, placed):
    """Take every factory and the bots' barriers away (their chunks must be loaded: go there first)."""
    for f, (ox, oz) in enumerate(places):
        with at_origin(ox, oz):
            x, y, z = bg.camera(5 * args.side)
            ctl.cmd("gamemode creative")
            bg.arrive(ctl, x, y, z)
            ctl("wait-for", "loaded", "--timeout", "120")
            bg.factory_clear(ctl, args.side)
            for name, (sx, sy, sz, at) in placed.items():
                if name != "primary" and at == f:
                    ctl.cmd(f"setblock {int(sx // 1)} {int(sy // 1) - 1} {int(sz // 1)} air")
    ctl.cmd("gamemode spectator")


def place_players(ctl, args, places, assign):
    """The primary to factory 0's camera, every bot to its spot by its factory (on the barrier
    build_factories put there), in creative."""
    spots = spots_of(args, places, assign)
    for i in range(1, args.players):
        name = f"{BOT_PREFIX}{i - 1}"
        x, y, z = spots[i]
        ctl.cmd(f"gamemode creative {name}")
        ctl.cmd(f"tp {name} {x:.2f} {y:.2f} {z:.2f} 0 0")
    with at_origin(*places[0]):
        x, y, z = bg.camera(5 * args.side)
    ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
    ctl.cmd("gamemode spectator")
    return {(f"{BOT_PREFIX}{i - 1}" if i else "primary"): [round(c, 2) for c in spots[i]] + [assign[i]]
            for i in range(args.players)}


def lan_check(ctl, expect):
    """LAN: the guests the host sees, and whether each stands where it was sent."""
    guests = ctl("lan", "status", check=False).get("guests") or []
    report = {}
    for g in guests:
        want = expect.get(g.get("name"))
        pos = g.get("position")
        if want and pos:
            report[g["name"]] = round(max(abs(pos[0] - want[0]), abs(pos[2] - want[2])), 1)
    return report


def write_summary(out, args, rows, placed, extra):
    keys = ["server.mspt_avg", "server.mspt_p95_worst_s", "server.mspt_max", "server.ticks_over_50",
            "server.tps", "server.cpu_cores", "server.rss_mb", "server.players",
            "server.net_out_kib_s", "server.player_out_p50_kib_s", "server.player_out_p95_kib_s",
            "server.player_out_max_kib_s", "client.avg_fps", "client.cpu.avg_ms",
            "proc.server.cores_avg", "proc.server.cores_peak", "proc.server.rss_mb_peak",
            "proc.game.cores_avg", "proc.game.cores_peak", "proc.game.rss_mb_peak",
            "proc.client.cores_avg", "proc.bots.cores_avg"]
    present = [k for k in keys if any(k in r for r in rows)]
    md = [f"# Multiplayer bench, {args.mode}, {args.factories} factories x {args.side ** 3} modules, "
          f"{args.players} players", "",
          *([f"Note: {args.note}", ""] if args.note else []),
          *([f"Server environment: {' '.join(args.server_env)}", ""] if args.server_env else []),
          f"seconds per repetition: {args.seconds}, settle: {args.settle} ticks, bot view distance "
          f"{args.view_distance}, factory spacing {args.spacing} blocks", "",
          "| rep | " + " | ".join(k for k in present) + " |",
          "|---|" + "---|" * len(present)]
    for i, r in enumerate(rows):
        md.append(f"| {i} | " + " | ".join(f"{r[k]:.1f}" if isinstance(r.get(k), (int, float)) else ""
                                          for k in present) + " |")
    mspt = [r["server.mspt_avg"] for r in rows if "server.mspt_avg" in r]
    per = [r["server.player_out_max_kib_s"] for r in rows if "server.player_out_max_kib_s" in r]
    md += ["", "MVP budget: "
           + (f"MSPT avg worst rep {max(mspt):.1f} ({'ok' if max(mspt) <= 25 else 'OVER'} <= 25); " if mspt else "no MSPT; ")
           + (f"per-player out max {max(per):.1f} KiB/s ({'ok' if max(per) <= 100 else 'OVER'} <= 100)" if per else "no traffic figure")]
    if extra:
        md += ["", "Bots' own counters (whole run, join burst included): "
               + ", ".join(f"{k} {v}" for k, v in extra.items())]
    state = mod_state(args)
    md += ["", "Players (x, y, z, factory):", ""] + [f"- {n}: {p}" for n, p in placed.items()]
    md += ["", "Measured build:", "",
           f"- game {state['exe']}, built {state['exe_mtime']}",
           f"- mods/create-sunrise {state['mod_head']}, local changes:",
           "```", state["mod_status"] or "(none)", "```",
           f"- core {state['core_head']}, local changes:",
           "```", state["core_status"] or "(none)", "```"]
    (out / "summary.md").write_text("\n".join(md) + "\n", encoding="utf-8")
    (out / "results.json").write_text(json.dumps(
        {"args": {k: str(v) for k, v in vars(args).items()}, "build": state, "players": placed,
         "reps": rows, "bots": extra}, indent=1), encoding="utf-8")
    print("\n".join(md))


def mod_state(args):
    """What was measured: the mod's and core's commits and local changes, and the game executable's time."""
    def git(*a):
        r = subprocess.run(["git", *a], capture_output=True, text=True)
        return r.stdout.rstrip() if r.returncode == 0 else f"(git failed: {r.stderr.strip()})"
    exe = Path(args.game)
    return {
        "mod_head": git("-C", str(ROOT / "mods" / "create-sunrise"), "rev-parse", "--short", "HEAD"),
        "mod_status": git("-C", str(ROOT / "mods" / "create-sunrise"), "status", "--short"),
        "core_head": git("-C", str(ROOT / "core"), "rev-parse", "--short", "HEAD"),
        "core_status": git("-C", str(ROOT / "core"), "status", "--short"),
        "exe": str(exe),
        "exe_mtime": dt.datetime.fromtimestamp(exe.stat().st_mtime).isoformat(timespec="seconds")
        if exe.exists() else None,
    }


def launch_client(ctl, args, *launch_args):
    """`sunrise-ctl launch` as the bench game is launched: from .local/game, with the prepared resources,
    the shared home and SUNRISE_HOME set."""
    home = Path(args.client_home).resolve()
    cmd = ctl.base + ["launch", "--game", str(Path(args.game).resolve()), *map(str, launch_args)]
    cmd += (["--resources", str(Path(args.resources).resolve())] if args.resources else [])
    cmd += ["--home", str(home)] + shlex.split(args.client_args)
    r = subprocess.run(cmd, cwd=args.client_cwd, env=dict(os.environ, SUNRISE_HOME=str(home)),
                       capture_output=True, text=True)
    last = r.stdout.strip().splitlines()[-1] if r.stdout.strip() else "{}"
    if r.returncode != 0 or '"error"' in last:
        sys.exit(f"launch failed ({r.returncode}): {' '.join(cmd)}\n{r.stdout}{r.stderr}")
    print(f"launched: {last}", flush=True)


def run(args, out):
    ctl = bg.Ctl(args.ctl, args.socket)
    places = origins(args.factories, args.spacing)
    assign = assignment(args.players, args.factories)
    server = bots = slow = None
    launched = False
    homes = [Path(os.environ.get("SUNRISE_HOME", "")), Path(args.client_home)]
    try:
        if args.mode == "dedicated":
            server = Server(args, out)
            server.prepare()
            server.start()
            homes = [server.dir]
            address = f"127.0.0.1:{args.port}"
            if args.client == "launch":
                launched = True  # set first: a launch that times out still leaves a game to quit
                launch_client(ctl, args, "--wait", "--server", address, "--name", args.client_name)
            else:
                if ctl("state").get("screen") != "title":
                    sys.exit("--client attach needs the running game on the title screen")
                ctl("connect", address, args.client_name)
            ctl("wait-for", "loaded", "--timeout", "180")
            server.console(f"op {args.client_name}")
            ctl("wait", 20)
        else:
            if args.client == "launch":
                launched = True
                launch_client(ctl, args, "--world", args.world, "--seed", args.seed, "--creative", "--wait")
            ctl("wait-for", "loaded", "--timeout", "120")
        prepare_client(ctl)
        for line in bg.SETTINGS:
            ctl.cmd(line)
        if not args.prebuilt:
            build_factories(ctl, args, places, assign)
        if args.build_only:
            # A template (tools/factory_stand.py): leave the primary at factory 0's camera and let the
            # finally below quit the client and stop the server, which saves the world.
            with at_origin(*places[0]):
                x, y, z = bg.camera(5 * args.side)
            ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
            ctl.cmd("gamemode spectator")
            ctl("wait", 100)
            return

        if args.mode == "lan":
            port = ctl("lan", "open", "0", "commands").get("port")
            if not port:
                sys.exit("lan open gave no port")
            address = f"127.0.0.1:{port}"
        if args.players > 1:
            bots = Bots(args.bots, address, args.players - 1, args, out,
                        extra=("--capture", args.capture) if args.capture else ())
            bots.start()
            bots.wait_online(args.players - 1, timeout=60 + 3 * args.players * args.join_every)
        placed = place_players(ctl, args, places, assign)
        if args.slow_kbps:
            # One player on a slow link, at factory 0 beside the primary: the server's sends to it back up.
            slow = Bots(args.bots, address, 1, args, out, name=SLOW_NAME,
                        extra=("--read-kbps", str(args.slow_kbps)))
            slow.start()
            slow.wait_online(1, timeout=120)
            with at_origin(*places[0]):
                x, y, z = bg.camera(5 * args.side)
            ctl.cmd(f"gamemode creative {SLOW_NAME}0")
            ctl.cmd(f"tp {SLOW_NAME}0 {x + 2} {y:.2f} {z} 0 0")
            placed[f"{SLOW_NAME}0"] = [x + 2, round(y, 2), z, 0]
        ctl("wait", args.settle)
        if args.mode == "lan" and args.players > 1:
            far = {n: d for n, d in lan_check(ctl, placed).items() if d > 3}
            if far:
                print(f"warning: guests away from their spot (blocks): {far}", file=sys.stderr)
        status = ctl("status", check=False)

        rows = []
        side = "server" if args.mode == "dedicated" else None
        exe = Path(args.game).name
        if server:
            clients = [p for p in game_pids(exe) if p != server.proc.pid]
            pids = {"server": server.proc.pid, "client": clients[-1] if clients else None}
        else:
            games = game_pids(exe)
            pids = {"game": games[-1] if games else None}
        if bots:
            pids["bots"] = bots.proc.pid
        for r in range(args.reps):
            fig, _ = measure(ctl, args, homes, side, out / f"rep{r}", pids)
            fig["block_entities"] = status.get("block_entities")
            rows.append(fig)
            print(f"rep {r}", json.dumps({k: v for k, v in fig.items() if k != "server.capture"}), flush=True)
            if bots and bots.proc.poll() is not None:
                print("warning: the bots ended before the measurement did (raise --bot-seconds)", file=sys.stderr)

        extra = bots.finish(timeout=args.bot_seconds + 60) if bots else None
        bots = None
        if slow:
            extra = {**(extra or {}), **(slow.finish(timeout=args.bot_seconds + 60) or {})}
            slow = None
        if args.mode == "lan":
            ctl("lan", "close", check=False)
        if not args.keep:
            clear_factories(ctl, args, places, placed)
        write_summary(out, args, rows, placed, extra)
    finally:
        if bots:
            bots.kill()
        if slow:
            slow.kill()
        if launched and not args.keep_client:
            with contextlib.suppress(Exception, SystemExit):
                ctl("quit", check=False)
                # The next run launches its own game: wait until this one has saved and exited.
                for _ in range(120):
                    reply = ctl("hello", check=False)
                    if isinstance(reply, dict) and "error" in reply:
                        break
                    time.sleep(1)
        elif server:
            with contextlib.suppress(Exception, SystemExit):
                ctl("disconnect", check=False)
        if server:
            server.stop()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ctl", default=shutil.which("sunrise-ctl") or str(RELEASE / f"sunrise-ctl{EXE}"))
    ap.add_argument("--socket", help="control endpoint (sunrise-ctl --socket)")
    ap.add_argument("--perf", default=str(RELEASE / f"sunrise-perf{EXE}"))
    ap.add_argument("--bots", default=str(RELEASE / f"sunrise-bots{EXE}"), help="the sunrise-bots executable")
    ap.add_argument("--mode", choices=["lan", "dedicated"], default="lan")
    ap.add_argument("--players", type=int, default=4, help="players in all, the primary client included")
    ap.add_argument("--factories", type=int, default=2, choices=[1, 2, 3])
    ap.add_argument("--side", type=int, default=2, help="modules per edge of each factory's grid (k^3 modules)")
    ap.add_argument("--spacing", type=int, default=640,
                    help="blocks between factories along x; > 2 x view distance x 16 keeps them independent")
    ap.add_argument("--seconds", type=float, default=10)
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--settle", type=int, default=400, help="ticks after placing the players, before measuring")
    ap.add_argument("--view-distance", type=int, default=10, help="the bots' (and dedicated server's) view distance")
    ap.add_argument("--simulation-distance", type=int, default=10, help="dedicated server's")
    ap.add_argument("--join-every", type=float, default=1, help="seconds between bot joins")
    ap.add_argument("--slow-kbps", type=float, default=0,
                    help="one more player, on a link of this many KiB/s (sunrise-bots --read-kbps), at factory 0; "
                         "it joins once the others are placed")
    ap.add_argument("--capture", default=None, metavar="FILE",
                    help="the first bot's play packets, uncompressed (sunrise-bots --capture), e.g. to weigh compression")
    ap.add_argument("--bot-payload", action="append", default=None, metavar="ID[=VERSION,FLOW,PHASE]",
                    help="a payload channel the bots declare (sunrise-bots --payload); default create:net")
    ap.add_argument("--bot-seconds", type=int, default=0,
                    help="how long the bots stay after the first joins (default: computed from the run)")
    ap.add_argument("--keep", action="store_true", help="leave the factories in the world")
    ap.add_argument("--prebuilt", action="store_true",
                    help="the world already holds the factories and the bots' barriers (a copy of a template made "
                         "with --build-only): do not build")
    ap.add_argument("--build-only", action="store_true",
                    help="build the factories into --world and stop (no bots, no measurement): a template")
    ap.add_argument("--out", type=Path, default=ROOT / "bench-results")
    ap.add_argument("--label", default="")
    ap.add_argument("--no-lock", action="store_true", help="do not take tools/benchlock.py's lock")
    ap.add_argument("--dry-run", action="store_true", help="print the plan and commands; touch nothing")
    c = ap.add_argument_group("primary client")
    c.add_argument("--client", choices=["launch", "attach"], default="launch",
                   help="launch: start the game (lan: into --world; dedicated: joined to the server), quit it "
                        "at the end; attach: use the running game (lan: in a world; dedicated: on the title screen)")
    c.add_argument("--client-cwd", default=str(ROOT / ".local" / "game"), help="the launched game's folder")
    c.add_argument("--client-home", default=os.environ.get("SUNRISE_HOME") or str(ROOT / ".local" / "home"))
    c.add_argument("--client-name", default="Host")
    c.add_argument("--client-args", default="", help="more arguments for the launched game")
    c.add_argument("--keep-client", action="store_true", help="leave a launched game running at the end")
    d = ap.add_argument_group("server")
    d.add_argument("--game", default=str(RELEASE / f"kubache{EXE}"))
    d.add_argument("--resources", default=str(ROOT / ".local" / "resources")
                   if (ROOT / ".local" / "resources").exists() else None)
    d.add_argument("--server-dir", default=str(ROOT / ".local" / "bench-server"))
    d.add_argument("--server-args", default="", help="more arguments for the dedicated server")
    d.add_argument("--server-env", action="append", default=[], metavar="KEY=VALUE",
                   help="an environment variable for the dedicated server only (repeatable)")
    ap.add_argument("--note", default="", help="free text recorded in the summary (what build was measured)")
    d.add_argument("--world", default=None,
                   help="the world: lan, a single-player save (never kubache-bench); dedicated, the server's; "
                        "default a fresh kubache-mp-<UTC time> per run, so a failed run's blocks never carry over")
    d.add_argument("--seed", type=int, default=1234)
    d.add_argument("--port", type=int, default=25575)
    d.add_argument("--accept-eula", action="store_true",
                   help="write eula=true into the server folder: only if the owner agreed to Minecraft's EULA")
    args = ap.parse_args()
    os.environ.setdefault("SUNRISE_HOME", str(Path(args.client_home).resolve()))
    if args.bot_payload is None:
        args.bot_payload = ["create:net"]

    if args.players < args.factories:
        ap.error("every factory needs a player near it to stay loaded: --players >= --factories")
    if args.mode == "lan" and args.players > LAN_MAX_PLAYERS:
        ap.error(f"a LAN world admits {LAN_MAX_PLAYERS} players, the host included: use --mode dedicated")
    if args.prebuilt and not args.world:
        ap.error("--prebuilt needs --world (a copy of a template)")
    if args.prebuilt and args.build_only:
        ap.error("--prebuilt and --build-only exclude each other")
    if args.world == "kubache-bench":
        ap.error("kubache-bench is the single-player bench world: keep multiplayer blocks out of it")
    if not args.bot_seconds:
        args.bot_seconds = int(args.players * args.join_every + args.settle / 20
                               + args.reps * (args.seconds + 20) + 90)
    args.perf = shutil.which(args.perf) or (args.perf if Path(args.perf).exists() else None)

    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    name = f"mp-{args.mode}-{args.factories}f-{args.players}p" + (f"-{args.label}" if args.label else "")
    args.world = args.world or f"kubache-mp-{stamp}"
    out = args.out / f"{name}-{stamp}"

    if args.dry_run:
        places = origins(args.factories, args.spacing)
        assign = assignment(args.players, args.factories)
        print(json.dumps({
            "out": str(out),
            "factories": [{"origin_xz": p, "box": at_box(p, args.side)} for p in places],
            "players": {("primary" if i == 0 else f"{BOT_PREFIX}{i - 1}"): f for i, f in enumerate(assign)},
            "bots_cmd": Bots(args.bots, "127.0.0.1:PORT", args.players - 1, args, out).cmd,
            "server_cmd": Server(args, out).cmd if args.mode == "dedicated" else None,
            "server_properties": server_properties(args) if args.mode == "dedicated" else None,
            "bots_exe_exists": Path(args.bots).exists(),
            "game_exe_exists": Path(args.game).exists(),
            "perf": args.perf,
        }, indent=1))
        return

    if not Path(args.bots).exists() and args.players > 1:
        sys.exit(f"no sunrise-bots at {args.bots}: build it (cd core; cargo build --release -p sunrise-bots)")
    out.mkdir(parents=True)
    lock = contextlib.nullcontext() if args.no_lock else bench_lock(f"bench_mp {name}", mode="measure")
    with lock:
        run(args, out)
    print(f"\nwrote {out}")


def at_box(origin, k):
    with at_origin(*origin):
        return bg.factory_box(k)


if __name__ == "__main__":
    main()
