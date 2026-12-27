#!/usr/bin/env python3
"""MC-00. Dedicated server, isolated fresh world, up to three real protocol bots.

Run with benchlock --game for a smoke check, --mode measure for a release profile.
The explorer flies at walking speed. Its path is a controlled proxy for exploration.
No production server connection. See docs/multicore.md for controls and caveats.
"""
import argparse
import hashlib
from itertools import combinations
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import socket
from statistics import mean
import subprocess
import tempfile
import time
from types import SimpleNamespace

import bench_mp as mp
from benchlock import bench_lock

ROOT = Path(__file__).resolve().parents[1]
SEED = -4248833908167684380
SPEED = 4.3
BOT_SEED = 12  # The first heading leads away from the pen, the second is almost opposite.
TRIO_SEED = 7  # Bot headings of about 140, 272 and 23 degrees, each away from spawn.
TRIO_STARTS = ((-576, 480), (16, -768), (704, 288))
# A stationary observer at the pen, stationary guests at spawn, explorers.
SCENES = {"T0": (0, 0, 0), "T1": (1, 0, 0), "T2": (2, 0, 0), "T3": (1, 1, 0),
          "T4": (1, 0, 0), "T5": (0, 0, 1), "T6": (0, 0, 1), "T7": (1, 0, 1),
          "T8": (0, 0, 2), "T9": (0, 0, 3)}
FIELDS = ("mspt_avg", "mspt_p50", "mspt_p95", "mspt_max", "tps", "players", "chunks",
          "entities", "cpu_process_cores", "rss_mb")


def scenario(name, cows, pregen=False, at_spawn=False):
    if pregen and name not in ("T5", "T7", "T9"):
        raise ValueError("--pregen is only for T5 and the T7/T9 controls")
    pen, spawn, moving = SCENES[name]
    if at_spawn:
        if name != "T1":
            raise ValueError("--at-spawn is only for the T1 exploration control")
        pen, spawn = 0, 1
    return dict(scene=name, pen=pen, spawn=spawn, moving=moving, players=pen + spawn + moving,
                cows=cows if name in ("T4", "T7") else 0, pregen=pregen or name == "T5")


def write(path, obj):
    path.write_text(json.dumps(obj, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def profile(perf, capture):
    def query(*args):
        data = subprocess.check_output([perf, "query", *args, capture, "--side", "server", "--limit", "1000"],
                                       encoding="utf-8")
        return json.loads(data)["rows"]

    health = query("series", *("h:" + field for field in FIELDS), "--every", "1")
    meta = query("meta")[0]
    net = query("net") if meta["sections"]["net"] else []
    catalog = query("counters")

    def series(*names):
        ids = [row["id"] for row in catalog if row["name"] in names]
        return query("series", *ids, "--every", "1") if ids else []

    summary = subprocess.check_output([perf, "summary", capture, "--side", "server"], encoding="utf-8")
    return dict(health=health, spans=query("spans"), mobs=query("world", "--by", "cost"),
                meta={k: meta[k] for k in ("seconds", "stop", "players", "build", "mods")},
                clients=[dict(name=r["name"], left=r["left_t"], sent=r["out_bytes"],
                              received=r["in_bytes"]) for r in net if r.get("name")],
                projection=series("mob_projection"), chunk_light_prep=series("chunk_light_prep"),
                chunk_light_cancelled=series("chunk_light_cancelled"),
                spawning=series("natural_spawning.attempts", "natural_spawning.spawns",
                                "natural_spawning.lists", "natural_spawning.copies"),
                workers=[s.strip() for s in summary.splitlines() if s.strip().startswith("workers ")],
                entities=query("world", "--by", "entity"), world=query("world"),
                worst=query("ticks", "--worst", "8"))


def player_names(scene):
    return {f"{prefix}{i}" for key, prefix in (("pen", "Observer"), ("moving", "Walker"), ("spawn", "Still"))
            for i in range(scene[key])}


def counters_per_tick(data, group, fields):
    """Approximate work per tick using only seconds with all counters and positive TPS."""
    def values(row):
        return {t: v for t, v in zip(row["t"], row["values"]) if v is not None}

    rates = {row["field"]: values(row) for row in data[group] if row["unit"] == "per_s"}
    counters = {field: rates.get(key, {}) for field, key in fields.items()}
    tps = values(next(row for row in data["health"] if row["field"] == "h:tps"))
    valid = [t for t, rate in tps.items() if rate > 0 and all(t in series for series in counters.values())]
    if not valid:
        return None
    result = {field: round(sum(series[t] / tps[t] for t in valid) / len(valid), 2)
              for field, series in counters.items()}
    return dict(samples=len(valid), **result)


def projection_per_tick(data):
    keys = ["breathing", "rebuilds", "rows"]
    if any(row["field"] == "x:mob_projection{kind=post_skips}" for row in data["projection"]):
        keys.extend(("post_skips", "handoffs"))
    return counters_per_tick(data, "projection", {key: f"x:mob_projection{{kind={key}}}" for key in keys})


def limit_server(pid, cpus):
    """Constrain only our dedicated server, after startup and before clients join."""
    import psutil
    import win32api
    import win32con
    import win32job as jobs

    process = psutil.Process(pid)
    if len(set(cpus)) != 2 or not set(cpus) <= set(process.cpu_affinity()) or max(cpus) >= 64:
        raise ValueError("select two different available CPU indices in the first processor group")
    job = jobs.CreateJobObject(None, "")
    info = jobs.JobObjectExtendedLimitInformation
    limits = jobs.QueryInformationJobObject(job, info)
    limits["BasicLimitInformation"].update(
        LimitFlags=jobs.JOB_OBJECT_LIMIT_AFFINITY | jobs.JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        Affinity=sum(1 << cpu for cpu in cpus))
    limits["ProcessMemoryLimit"] = 4 * 1024**3
    jobs.SetInformationJobObject(job, info, limits)
    handle = win32api.OpenProcess(win32con.PROCESS_SET_QUOTA | win32con.PROCESS_TERMINATE, False, pid)
    try:
        jobs.AssignProcessToJobObject(job, handle)
    finally:
        handle.Close()
    if (set(process.cpu_affinity()) != set(cpus)
            or jobs.QueryInformationJobObject(job, info)["ProcessMemoryLimit"] != 4 * 1024**3):
        raise RuntimeError("could not verify server limits")
    return job


def spawning_per_tick(data):
    keys = ["attempts", "spawns"]
    if any(row["field"] in ("x:natural_spawning.lists", "x:natural_spawning.copies")
           for row in data["spawning"]):
        keys.extend(("lists", "copies"))
    return counters_per_tick(data, "spawning", {key: f"x:natural_spawning.{key}" for key in keys})


def check_spawn_control(data, copy_lists, spawn_profile):
    counts = data["spawning_per_tick"]
    if copy_lists or spawn_profile:
        if not counts or "copies" not in counts or counts["lists"] <= 0:
            raise ValueError("no spawn list measurements, check the build and scene")
        if copy_lists and counts["copies"] != counts["lists"]:
            raise ValueError("spawn list control did not copy every list")
    if spawn_profile and not any(row["name"] == "sn_lists" for row in data["spans"]):
        raise ValueError("missing detailed spawn timings")


def validate(data, scene, seconds):
    meta = data["meta"]
    if not meta["stop"] or meta["stop"]["reason"] != "normal" or abs(meta["seconds"] - seconds) > 1:
        raise ValueError("aborted or truncated server profile")
    if (meta["players"] != scene["players"] or {r["name"] for r in data["clients"]} != player_names(scene)
            or any(r["left"] is not None for r in data["clients"])):
        raise ValueError("wrong players in server profile")
    series = {row["field"].split(":", 1)[-1]: row["values"] for row in data["health"]}
    players = [x for x in series["players"] if x is not None]
    if len(players) < seconds - 2 or any(x != scene["players"] for x in players):
        raise ValueError("incomplete window or wrong player count")
    if not data["spans"] or any(sum(x is not None and x > 0 for x in series[field]) < seconds - 2
                                for field in ("tps", "mspt_avg")):
        raise ValueError("no tick data (check pause)")
    cows = sum(row["count"] for row in data["entities"] if row["name"] == "minecraft:cow")
    if cows < scene["cows"]:
        raise ValueError(f"expected at least {scene['cows']} cows, saw {cows}")
    ticked = sum(row["mobs_ticked"] for row in data["mobs"] if row["name"] == "minecraft:cow")
    if ticked < scene["cows"] * 0.95:
        raise ValueError(f"only {ticked} active cows per tick")


def await_log(server, start, text, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline and server.proc.poll() is None:
        if any(text in line for line in server.lines[start:]):
            return
        time.sleep(0.25)
    raise RuntimeError(f"missing console confirmation {text!r}, see server.log")


def prepare_pen(server, scene):
    # All observers see the same structure in the empty and populated controls.
    server.console("forceload add 1024 1024 1039 1039")
    for _ in range(90):
        start = len(server.lines)
        server.console("execute if loaded 1032 160 1032 run say MC_READY")
        time.sleep(1)
        if any("MC_READY" in line for line in server.lines[start:]):
            break
    else:
        raise RuntimeError("pen chunk did not load")
    server.console("fill 1025 159 1025 1038 162 1038 minecraft:stone hollow")
    server.console("fill 1026 162 1026 1037 162 1037 minecraft:air")
    for i in range(scene["cows"]):
        x, z = 1027 + i % 10, 1027 + i // 10
        server.console(f'summon minecraft:cow {x}.5 160 {z}.5 {{PersistenceRequired:1b,Tags:["mc_pen"]}}')
    for i in range(scene["pen"]):
        server.console(f"tp Observer{i} {1026+i}.5 160 1026.5")
    server.console("forceload remove 1024 1024 1039 1039")


def check_herd(server, scene):
    if scene["cows"]:
        # The world profile also counts naturally spawned animals outside the pen.
        start = len(server.lines)
        server.console("execute if entity @e[type=minecraft:cow,tag=mc_pen,x=1025,y=159,z=1025,dx=13,dy=4,dz=13]")
        await_log(server, start, f"Test passed. Count: {scene['cows']}\n", 10)


def check_border(server, place):
    """Two persistent markers in adjacent chunks, outside the pen."""
    server.console("forceload add 1024 1024 1040 1039")
    for _ in range(90):
        start = len(server.lines)
        server.console("execute if loaded 1039 167 1032 if loaded 1040 167 1032 run say MC_BOTH_LOADED")
        time.sleep(1)
        if any("MC_BOTH_LOADED" in line for line in server.lines[start:]):
            break
    else:
        raise RuntimeError("pen and neighbour did not load")
    if place:
        server.console("setblock 1039 167 1032 minecraft:glowstone")
        server.console("setblock 1040 167 1032 minecraft:blue_stained_glass")
    start = len(server.lines)
    server.console("execute if block 1039 167 1032 minecraft:glowstone "
                   "if block 1040 167 1032 minecraft:blue_stained_glass run say MC_BORDER_OK")
    await_log(server, start, "MC_BORDER_OK", 15)


def restart_server(first, opt, scene, out):
    # A new process on the same temporary world. Never repeat the setup commands.
    logs = out / "restart"
    logs.mkdir()
    server = mp.Server(first.args, logs)
    server.env = first.env.copy()
    job = bot = None
    try:
        server.start(timeout=300)
        if opt.windows_cpus:
            job = limit_server(server.proc.pid, opt.windows_cpus)
        bot = mp.Bots(str(opt.bin / ("sunrise-bots" + mp.EXE)), f"127.0.0.1:{first.args.port}",
                      1, first.args, logs, name="Observer")
        bot.start()
        bot.wait_online(1, timeout=120)
        server.console("tp Observer0 1026.5 160 1026.5")
        check_border(server, place=False)
        check_herd(server, scene)
    finally:
        if bot and bot.proc:
            bot.kill()
            bot.proc.wait(timeout=15)
        server.stop(timeout=120)
        if job:
            job.Close()
    if server.proc.returncode != 0:
        raise RuntimeError("unclean stop after restart")
    write(out / "restart.json", dict(cows=scene["cows"], border_blocks=2))


def check_route(samples, scene, seconds):
    expected = player_names(scene)
    if len(samples) < seconds - 1 or any(r["paused"] or set(r["positions"]) != expected for r in samples):
        raise ValueError("pause, incomplete observation or wrong players")
    for name in expected:
        route = [r["positions"][name] for r in samples]
        if name.startswith("Observer") and any(not (1025 <= x <= 1039 and 159 <= y <= 163 and 1025 <= z <= 1039)
                                               for x, y, z in route):
            raise ValueError("observer left the pen")
        if name.startswith("Walker"):
            distance = math.dist(route[0][::2], route[-1][::2])
            if distance < SPEED * (seconds - 1) * 0.75:
                raise ValueError(f"{name} moved only {distance:.1f} blocks, check terrain and chunk delivery")
    if scene["scene"] == "T9":
        for r in samples:
            for a, b in combinations(r["positions"].values(), 2):
                if math.dist(a[::2], b[::2]) < 1152:
                    raise ValueError("the three exploration areas overlap")
        for i, origin in enumerate(TRIO_STARTS):
            route = [r["positions"][f"Walker{i}"][::2] for r in samples]
            if math.dist(route[-1], origin) <= math.dist(route[0], origin):
                raise ValueError("explorer returned to the starting area")
    elif len(expected) == 2:
        distances = [math.dist(*(p[::2] for p in r["positions"].values())) for r in samples]
        if scene["pen"] == 1 and min(distances) < 512:
            raise ValueError("second player approached the pen")
        if scene["moving"] == 2 and distances[-1] - distances[0] < SPEED * (seconds - 1):
            raise ValueError("explorers did not diverge")


def observe(endpoint, seconds, pid):
    try:
        import psutil
        process = psutil.Process(pid)
    except ImportError:
        process = None
    info = json.loads(endpoint.read_text(encoding="utf-8"))
    samples = []
    with socket.create_connection(("127.0.0.1", info["port"]), timeout=15) as conn, \
            conn.makefile("r", encoding="utf-8") as reader:
        conn.sendall(("auth " + info["token"] + "\n").encode())
        if "ok" not in json.loads(reader.readline()):
            raise RuntimeError("local control failed")
        start = time.monotonic()
        for i in range(seconds):
            time.sleep(max(0, start + i - time.monotonic()))
            conn.sendall(b"server-status\n")
            status = json.loads(reader.readline())
            samples.append(dict(t=round(time.monotonic() - start, 3), paused=status["paused"],
                                tps=status["tps"], mspt=status["mspt"], chunks=status["chunks"],
                                positions={p["name"]: p["position"] for p in status["players"]}))
            if process:
                samples[-1]["thread_cpu_s"] = {str(r.id): round(r.user_time + r.system_time, 6)
                                                for r in process.threads()}
                samples[-1]["system_steal_s"] = getattr(psutil.cpu_times(), "steal", None)
    return samples


def explorer_delivery(samples, count):
    """Intervals between complete bot reports inside the recording, excluding warmup."""
    expected = {f"Walker{i}" for i in range(count)}
    if len(samples) < 2:
        raise ValueError("need two bot reports for chunk delivery")
    reports = [{row["name"]: row for row in sample.get("explorers") or []} for sample in samples]
    if any(set(report) != expected for report in reports):
        raise ValueError("missing per-explorer counters, rebuild sunrise-bots")
    delivery = {}
    for name in sorted(expected):
        unique = reports[-1][name]["unique"] - reports[0][name]["unique"]
        waited = reports[-1][name]["waited_ticks"] - reports[0][name]["waited_ticks"]
        delivery[name] = dict(unique=unique, waited_ticks=waited)
    return delivery


def check_air(server, out):
    """After T1, exercise the real guest and mob air paths outside the recording."""
    for command in (
        "fill 1026 159 1026 1032 163 1028 minecraft:glass",
        "fill 1027 160 1027 1027 162 1027 minecraft:water",
        "fill 1031 160 1027 1031 162 1027 minecraft:water",
        "item replace entity Observer0 armor.head with create:copper_diving_helmet",
        'item replace entity Observer0 armor.chest with create:copper_backtank[minecraft:custom_data={"create:backtank_air":900}]',
        "gamemode survival Observer0",
        "tp Observer0 1027.5 160 1027.5",
        'summon minecraft:pig 1031.5 160 1027.5 {Tags:["aircheck"],NoAI:1b,NoGravity:1b,Air:30s}',
    ):
        server.console(command)

    def read_air(label, remove_helmet=False):
        start = len(server.lines)
        server.console("data get entity Observer0 Air")
        server.console("data get entity Observer0 equipment")
        server.console("data get entity @e[tag=aircheck,limit=1] Health")
        if remove_helmet:
            server.console("item replace entity Observer0 armor.head with minecraft:air")
        server.console(f"say {label}")
        await_log(server, start, label, 10)
        lines = "".join(server.lines[start:])
        air = re.search(r"entity data: (-?\d+)s", lines)
        tank = re.search(r'create:backtank_air"?\s*:\s*(\d+)', lines)
        pig = re.search(r"entity data: ([\d.]+)f", lines)
        if not (air and tank and pig):
            raise ValueError(f"{label} missing player air, tank or pig health, see server.log")
        return dict(air=int(air[1]), tank=int(tank[1]), pig_health=float(pig[1]))

    time.sleep(3)
    helmet = read_air("MC_HELMET", remove_helmet=True)
    time.sleep(2)
    bare = read_air("MC_NO_HELMET")
    write(out / "air.json", dict(helmet=helmet, bare=bare))
    if not (helmet["air"] == 300 and 0 < helmet["tank"] < 900 and bare["air"] < 300
            and bare["tank"] == helmet["tank"] and 0 < bare["pig_health"] < helmet["pig_health"] <= 10):
        raise ValueError("unexpected underwater breathing, see air.json")


def profile_seconds(opt):
    if not opt.capture_arrival:
        return opt.seconds
    if opt.scene != "T9" or opt.seconds + opt.warmup + 2 > 600:
        raise ValueError("--capture-arrival requires T9 with warmup + seconds <= 598")
    return opt.seconds + opt.warmup + 2


def capture_scene(server, bots, scene, opt, out, endpoint):
    def join(prefix, count, extra=()):
        args = server.args
        bot = mp.Bots(str(opt.bin / ("sunrise-bots" + mp.EXE)), f"127.0.0.1:{args.port}",
                      count, args, out, name=prefix, extra=extra)
        bots.append(bot)
        bot.start()
        bot.wait_online(count, timeout=120)

    server.console("gamerule respawn_radius 0")
    if scene["pregen"]:
        # Cover the complete route and the view around it, regardless of bot heading.
        radius = int(SPEED * (opt.seconds + opt.warmup + 15)) + 16 * (opt.view + 3)
        centers = [f" {x} {z}" for x, z in TRIO_STARTS] if opt.scene == "T9" else [""]
        for center in centers:
            start = len(server.lines)
            server.console(f"pregen start {radius} circle{center}")
            await_log(server, start, "Pregenerating ", 15)
            await_log(server, start, "Done. Pregenerating ", 3600)
    # Do not let the length of pregeneration decide the time or weather at spawn.
    server.console("gamerule advance_time false")
    server.console("gamerule advance_weather false")
    if opt.no_spawns:
        start = len(server.lines)
        server.console("gamerule spawn_mobs false")
        await_log(server, start, "Game rule spawn_mobs is now set to false", 10)
    server.console("time set noon")
    server.console("weather clear")
    if scene["pen"]:
        join("Observer", scene["pen"])
        prepare_pen(server, scene)
    if scene["spawn"]:
        join("Still", scene["spawn"])
    if scene["moving"]:
        flight = ("--follow-surface",) if opt.follow_surface else ("--height", "32")
        join("Walker", scene["moving"], ("--behaviour", "explore", "--explore-speed", str(SPEED),
                                         "--seed", str(TRIO_SEED if opt.scene == "T9" else BOT_SEED),
                                         *flight))
        if opt.scene == "T9":
            if opt.capture_arrival:
                # Leave two full reports before the sweep so the counter has a baseline.
                server.console(f"sunrise-report {profile_seconds(opt)}")
                time.sleep(2)
            for i, (x, z) in enumerate(TRIO_STARTS):
                server.console(f"tp Walker{i} {x} 180 {z}")
    if opt.capture_arrival:
        arrival = observe(endpoint, opt.warmup, server.proc.pid)
        write(out / "arrival.json", arrival)
        time.sleep(max(0, opt.warmup - arrival[-1]["t"]))
    else:
        time.sleep(opt.warmup)
    check_herd(server, scene)
    print(f"{scene['scene']} checking movement for {opt.seconds}s", flush=True)
    offsets = [len(bot.lines) for bot in bots]
    if not opt.capture_arrival:
        server.console(f"sunrise-report {opt.seconds}")
    observations = observe(endpoint, opt.seconds, server.proc.pid)
    write(out / "observations.json", observations)
    time.sleep(max(0, opt.seconds - observations[-1]["t"]))
    logs = [bot.lines[offset:] for bot, offset in zip(bots, offsets)]
    time.sleep(2)
    check_herd(server, scene)
    # Keep delivery diagnostics even for a rejected run with stationary players.
    for bot, lines in zip(bots, logs):
        samples = []
        for line in lines:
            try:
                sample = json.loads(line)
            except ValueError:
                continue
            if isinstance(sample, dict) and "online" in sample:
                samples.append(sample)
        if not samples or any(r["online"] != bot.online or r["failed"] for r in samples) or not bot.online:
            raise RuntimeError(f"{bot.name} lost connection")
        if bot.name == "Walker":
            if opt.scene == "T9" or samples[0].get("explorers"):
                delivery = explorer_delivery(samples, scene["moving"])
                write(out / "delivery.json", delivery)
                stalled = [name for name, result in delivery.items() if result["unique"] <= 0]
                if stalled:
                    raise RuntimeError(f"{', '.join(stalled)} received no new chunks, see delivery.json")
            elif samples[-1]["unique"] <= samples[0]["unique"]:
                raise RuntimeError("explorer received no new chunks")
    check_route(observations, scene, opt.seconds)
    if opt.air_check:
        check_air(server, out)


def run(opt):
    scene = scenario(opt.scene, opt.cows, opt.pregen, opt.at_spawn)
    perf = opt.bin / ("sunrise-perf" + mp.EXE)
    game = (opt.game or opt.bin / ("kubache" + mp.EXE)).resolve()
    if not opt.smoke and any(p.lower() == "fast" for p in game.parts):
        raise ValueError("use --smoke for a fast build")
    for path in (game, perf, opt.bin / ("sunrise-bots" + mp.EXE)):
        if not path.is_file():
            raise FileNotFoundError(path)
    if "eula=true" not in opt.eula.read_text(encoding="utf-8").splitlines():
        raise ValueError("the existing bench eula.txt must record acceptance")
    parent = ROOT / "bench-results" / "multicore"
    parent.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix=opt.scene + "-", dir=parent))
    print(out, flush=True)
    manifest = dict(**scene, seed=SEED, bot_seed=TRIO_SEED if opt.scene == "T9" else BOT_SEED,
                    starts=TRIO_STARTS if opt.scene == "T9" else None, speed=SPEED, view=opt.view, simulation=3,
                    seconds=opt.seconds, warmup=opt.warmup, smoke=opt.smoke, masks=opt.masks,
                    breathe_all=opt.breathe_all, air_check=opt.air_check, owner_chunks=opt.owner_chunks,
                    job_threads=opt.job_threads, no_spawns=opt.no_spawns,
                    copy_spawn_lists=opt.copy_spawn_lists, spawn_profile=opt.spawn_profile,
                    follow_surface=opt.follow_surface, mob_post_all=opt.mob_post_all,
                    windows_cpus=opt.windows_cpus, restart_check=opt.restart_check,
                    capture_arrival=opt.capture_arrival, profile_seconds=profile_seconds(opt),
                    platform=platform.system(), logical_cpus=os.cpu_count(), workers=opt.workers,
                    exe_sha256=hashlib.sha256(game.read_bytes()).hexdigest())
    write(out / "scene.json", manifest)
    with tempfile.TemporaryDirectory(dir=out) as folder:
        scratch = Path(folder)
        home = scratch / "home"
        shutil.copytree(ROOT / ".local/home/jars", home / "jars")
        shutil.copyfile(opt.eula, scratch / "eula.txt")
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        args = SimpleNamespace(game=game, world="mc", seed=SEED, server_dir=scratch, resources=ROOT / ".local/resources",
                               port=port, players=scene["players"], view_distance=opt.view, simulation_distance=3,
                               accept_eula=False, bot_payload=["create:net"], bot_seconds=opt.seconds + opt.warmup + 420,
                               join_every=1, server_args="", server_env=[])
        server = mp.Server(args, out)
        endpoint = scratch / ".sunrise" / "engine.json"
        endpoint.parent.mkdir(mode=0o700)
        server.cmd[1:1] = ["--control-socket", str(endpoint)]
        for key in ("SUNRISE_SERIAL_TICK", "SUNRISE_PARALLEL_TICK", "SUNRISE_CONTROL", "SUNRISE_WORKER_THREADS",
                    "SUNRISE_JOB_THREADS"):
            server.env.pop(key, None)
        if opt.workers:
            server.env["SUNRISE_WORKER_THREADS"] = str(opt.workers)
        if opt.job_threads:
            server.env["SUNRISE_JOB_THREADS"] = str(opt.job_threads)
        server.env.update(SUNRISE_HOME=str(home), SUNRISE_LAUNCHER_HOME=str(scratch / "launcher"),
                          XDG_DATA_HOME=str(scratch / "data"), XDG_CONFIG_HOME=str(scratch / "config"),
                          SUNRISE_LAUNCHER_NO_SELF_UPDATE="1", SUNRISE_NO_AUDIO="1",
                          SUNRISE_RANDOM_TICK_MASKS=str(opt.masks), KUBACHE_FACTORY="new",
                          SUNRISE_CHUNK_PREP="0" if opt.owner_chunks else "1",
                          SUNRISE_COPY_SPAWN_LISTS="1" if opt.copy_spawn_lists else "0",
                          SUNRISE_SPAWN_PROFILE="1" if opt.spawn_profile else "0",
                          KUBACHE_MOB_POST_ALL="1" if opt.mob_post_all else "0",
                          KUBACHE_BREATHE_ALL="1" if opt.breathe_all else "0")
        server.prepare()
        if scene["pregen"]:
            with (scratch / "server.properties").open("a") as f:
                f.write("sunrise-pregen=true\n")
        bots = []
        job = None
        try:
            server.start(timeout=300)
            if opt.windows_cpus:
                job = limit_server(server.proc.pid, opt.windows_cpus)
            capture_scene(server, bots, scene, opt, out, endpoint)
            if opt.restart_check:
                check_border(server, place=True)
        finally:
            for bot in bots:
                bot.kill()
                if bot.proc:
                    bot.proc.wait(timeout=15)
            server.stop(timeout=120)
            if job:
                job.Close()
            for path in (scratch / "reports").glob("*.hzperf"):
                shutil.copyfile(path, out / path.name)
        if server.proc.returncode != 0:
            raise RuntimeError("unclean server stop, see server.log")
        if opt.restart_check:
            restart_server(server, opt, scene, out)
    files = list(out.glob("*.hzperf"))
    if len(files) != 1:
        raise RuntimeError("expected one server profile, see server.log")
    data = profile(perf, files[0])
    validate(data, scene, profile_seconds(opt))
    data["projection_per_tick"] = projection_per_tick(data)
    if opt.mob_post_all:
        counters = data["projection_per_tick"]
        if not counters or counters.get("post_skips") != 0 or not counters.get("handoffs"):
            raise ValueError("missing or inactive full mob Post control")
    data["spawning_per_tick"] = spawning_per_tick(data)
    check_spawn_control(data, opt.copy_spawn_lists, opt.spawn_profile)
    write(out / "profile.json", data)
    if data["projection_per_tick"]:
        print("Estimated work per tick", data["projection_per_tick"], flush=True)
    if data["spawning_per_tick"]:
        print("Estimated natural spawning per tick", data["spawning_per_tick"], flush=True)
    if data["chunk_light_prep"]:
        print("Generated columns per second by preparation path",
              {row["field"]: round(mean(samples), 2) for row in data["chunk_light_prep"]
               if (samples := [x for x in row["values"] if x is not None])}, flush=True)
    print("Validated the scene and profile.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", choices=SCENES)
    parser.add_argument("--bin", type=Path, default=ROOT / "core/target/fast")
    parser.add_argument("--game", type=Path)
    parser.add_argument("--eula", type=Path, required=True, help="already accepted bench eula.txt")
    parser.add_argument("--cows", type=int, default=32, choices=range(101), metavar="0..100")
    parser.add_argument("--pregen", action="store_true")
    parser.add_argument("--at-spawn", action="store_true", help="T1 at the starting point of T5 and T6")
    parser.add_argument("--breathe-all", action="store_true", help="restore Create's full breathing subscription")
    parser.add_argument("--mob-post-all", action="store_true", help="restore Create's full mob Post subscription")
    parser.add_argument("--windows-cpus", type=int, nargs=2, metavar=("CPU1", "CPU2"),
                        help="after startup restrict the Windows server to these two CPUs and 4 GiB commit")
    parser.add_argument("--restart-check", action="store_true", help="reload T4/T7 pen and chunk border markers")
    parser.add_argument("--owner-chunks", action="store_true", help="scan newly generated light sections on the tick")
    parser.add_argument("--no-spawns", action="store_true", help="diagnostic control with spawn_mobs false")
    parser.add_argument("--copy-spawn-lists", action="store_true", help="control with mutable spawn lists")
    parser.add_argument("--spawn-profile", action="store_true", help="time individual spawn checks (adds overhead)")
    parser.add_argument("--follow-surface", action="store_true", help="fly low over the overworld heightmap")
    parser.add_argument("--capture-arrival", action="store_true",
                        help="include T9 teleport and warmup in the server profile")
    parser.add_argument("--job-threads", type=int, choices=range(1, 257), metavar="1..256",
                        help="override SUNRISE_JOB_THREADS for the chunk job pool")
    parser.add_argument("--air-check", action="store_true", help="after T1 check survival diving and mob drowning")
    parser.add_argument("--workers", type=int, choices=range(1, 257), metavar="1..256",
                        help="SUNRISE_WORKER_THREADS budget, independent of OS CPU affinity")
    parser.add_argument("--masks", type=int, choices=range(9), default=0)
    parser.add_argument("--seconds", type=int, default=300)
    parser.add_argument("--warmup", type=int, default=60)
    parser.add_argument("--view", type=int, default=12)
    parser.add_argument("--smoke", action="store_true", help="functional check only")
    opt = parser.parse_args()
    try:
        profile_seconds(opt)
    except ValueError as exc:
        parser.error(str(exc))
    if opt.follow_surface and not SCENES[opt.scene][2]:
        parser.error("--follow-surface requires moving explorers")
    if opt.windows_cpus and (os.name != "nt" or opt.workers != 2):
        parser.error("--windows-cpus requires Windows and --workers 2")
    if opt.restart_check and (not opt.smoke or opt.scene not in ("T4", "T7") or opt.cows < 1):
        parser.error("--restart-check requires T4/T7 --smoke with cows")
    if (opt.no_spawns or opt.scene == "T0") and (opt.copy_spawn_lists or opt.spawn_profile):
        parser.error("spawn list controls require players and natural spawning")
    if opt.air_check and (not opt.smoke or opt.scene != "T1" or opt.at_spawn):
        parser.error("--air-check requires T1 --smoke at the pen")
    if not 5 <= opt.seconds <= 600 or not 1 <= opt.warmup <= 600 or not 3 <= opt.view <= 32:
        parser.error("seconds 5..600, warmup 1..600, view 3..32")
    with bench_lock("mc-" + opt.scene, mode="shared" if opt.smoke else "measure", game=opt.smoke):
        run(opt)


if __name__ == "__main__":
    main()
