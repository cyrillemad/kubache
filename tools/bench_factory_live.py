#!/usr/bin/env python3
"""Compare Create, graph observation and live press intervals on fresh copies of one local save.

Use a trusted local world backup and matching server, resources and mod profile. Only the
world's level.dat, data and dimensions are extracted. Runs bind to loopback, start frozen
and keep their own saves and logs for stock checks. No player files or remote commands.
"""
import argparse
import json
import os
from pathlib import Path
import queue
import re
import shutil
import subprocess
import threading
import time
import zipfile

import benchlock


def prepare(args, dest):
    dest.mkdir()
    with zipfile.ZipFile(args.snapshot) as archive:
        archive.extract("world/level.dat", dest)
        for name in archive.namelist():
            if name.startswith(("world/dimensions/", "world/data/")):
                archive.extract(name, dest)
    cfg = dest / "sunrise-mod-data/create"
    cfg.mkdir(parents=True)
    (cfg / "chunkload.cfg").write_text("mode = always-active\n", encoding="utf8")
    seed = dest / "world/create/always-active.txt"
    seed.parent.mkdir(exist_ok=True)
    shutil.copyfile(args.seeds, seed)
    prepare_server(args, dest)


def prepare_server(args, dest):
    shutil.copyfile(args.eula, dest / "eula.txt")
    (dest / "server.properties").write_text(
        "server-ip=127.0.0.1\nserver-port=28744\nwhite-list=true\nonline-mode=false\n"
        "enforce-secure-profile=false\nmax-players=1\nview-distance=5\nsimulation-distance=5\n"
        "pause-when-empty-seconds=0\nenable-query=false\nenable-rcon=false\n", encoding="utf8")


def rig(cmd, x, y, z, phase, supply, reverse=False, split=False):
    """Only in the disposable copy. Place belts first so funnels see their support."""
    def put(dx, dy, dz, block):
        if reverse:
            dx, dz = -dx, 10 - dz
            block = re.sub(r"north|south|east|west", lambda m: {
                "north": "south", "south": "north", "east": "west", "west": "east"}[m[0]], block)
        cmd(f"setblock {x+dx} {y+dy} {z+dz} {block}")

    if phase == 0:
        for i, part in enumerate(("start", "middle", "middle", "middle", "end")):
            put(0, 0, i, f"create:belt[part={part},facing=south,slope=horizontal]")
        put(-1, 0, 0, "create:creative_motor[facing=east]")
        put(0, 2, 2, "create:mechanical_press[facing=west]")
        put(-1, 2, 2, "create:creative_motor[facing=east]")
        if not reverse or split:
            put(0, 1, 5, "minecraft:chest[facing=north]")
        if not (reverse and split):
            put(0, 1, -1, "minecraft:chest[facing=south]")
    elif phase == 1:
        put(0, 1, 4, "create:andesite_belt_funnel[facing=north,shape=retracted,powered=false]")
        put(0, 1, 0, "create:andesite_belt_funnel[facing=south,shape=pushing,powered=false]")
    elif not (split and reverse):
        cmd(f"item replace block {x} {y+1} {z+11 if reverse else z-1} container.0 with minecraft:iron_ingot {2 * supply - 1 if split else supply}")


# A 15-block footprint including both chests, entirely within one chunk
# when started at local z=1. The two outer belts have funnels. Only the
# three plain middle belts may participate in a forecast.
ROUTE_SPANS = ((0, 2), (2, 3), (5, 3), (8, 3), (11, 2))


def build_route(cmd, sprint, site):
    x, y, z = site
    for start, length in ROUTE_SPANS:
        for i in range(length):
            part = "start" if i == 0 else "end" if i == length - 1 else "middle"
            cmd(f"setblock {x} {y} {z+start+i} create:belt[part={part},facing=south,slope=horizontal]")
        cmd(f"setblock {x-1} {y} {z+start} create:creative_motor[facing=east]")
    cmd(f"setblock {x} {y+1} {z-1} minecraft:chest[facing=south]")
    cmd(f"setblock {x} {y+1} {z+13} minecraft:chest[facing=north]")
    sprint(10)
    cmd(f"setblock {x} {y+1} {z+12} create:andesite_belt_funnel[facing=north,shape=retracted,powered=false]")
    cmd(f"setblock {x} {y+1} {z} create:andesite_belt_funnel[facing=south,shape=pushing,powered=false]")
    sprint(10)


def route_stock(cmd, wait, site, sent, travelling=0):
    x, y, z = site
    ends = (z - 1, z + 13)
    for pos in ends:
        cmd(f"data get block {x} {y+1} {pos} Items")
    for start, length in ROUTE_SPANS:
        cmd(f"create_debug belts {x} {y} {z+start} {x} {y} {z+start+length-1}")
    source, target = [chest_count(wait, x, y, pos, "minecraft:iron_ingot") for pos in ends]
    stacks = [belt_counts(wait, x, y, z + start) for start, _ in ROUTE_SPANS]
    if any(set(items) - {"minecraft:iron_ingot"} for items in stacks):
        raise RuntimeError(f"unexpected route product {stacks}")
    belts = [sum(items.values()) for items in stacks]
    if source or sum(belts) != travelling or target != sent - travelling:
        raise RuntimeError(f"route expected {sent=} {travelling=}, got {source=} {belts=} {target=}")
    return dict(source=source, target=target, belts=belts)


def reports(log):
    windows = []
    for line in log.splitlines():
        if "[probe] report over" in line:
            windows.append({})
        peak = re.search(r"\[probe\] peak factory\.route_eta_ticks (\d+)", line)
        if peak:
            windows[-1]["factory.route_eta_ticks.peak"] = int(peak[1])
        match = re.search(r"\[probe\] [tn] (\S+) ([\d.]+)(?: us/tick ([\d.]+) calls/tick)?", line)
        if match:
            key, value, calls = match.groups()
            if key in {"factory", "transport.pipe", "transport.dormant", "post", "post.persist_publish"} or key.startswith(
                    ("factory.", "persist.", "entity_data.")):
                windows[-1][key] = float(value)
                if calls:
                    windows[-1][key + ".calls"] = float(calls)
    if not windows:
        raise RuntimeError("no Create probe windows")
    return windows


def drain_cost(log):
    """Whole kinetic phase peak includes grouping and dispatch. Solver totals are rounded."""
    ticks = None
    total = peak = 0.0
    windows = 0
    phase = None
    peaks = []
    for line in log.splitlines():
        header = re.search(r"\[probe\] report over (\d+) server ticks", line)
        if header:
            ticks = int(header[1])
            phase = {}
        if phase is not None and "[probe] t create::glue::kinetics::Kinetics " in line:
            phase["peak"] = float(re.search(r"max ([\d.]+) us", line)[1])
        if "[probe] t factory.offline_settle " not in line:
            continue
        sample = re.search(r"offline_settle ([\d.]+) us/tick .* max ([\d.]+) us", line)
        if not ticks or not sample:
            raise RuntimeError("missing offline timer or report duration")
        total += ticks * float(sample[1])
        peak = max(peak, float(sample[2]))
        windows += 1
        peaks.append(phase)
    if not windows:
        raise RuntimeError("no offline solver timings")
    kinetic = max(s["peak"] for s in peaks) if all("peak" in s for s in peaks) else None
    return dict(solver_total_us_approx=round(total, 1), longest_solver_us=peak,
                kinetics_peak_us=kinetic, windows=windows)


def check_handoffs(log, press):
    """Every control line must publish once, even when totals happen to balance."""
    x, y, z, n = press
    expected = {(x + 3 * (i % 2), y + 5 * (i // 2), z) for i in range(n)}
    seen = set()
    for coords in re.findall(r"\[math\] offline controller=\[([^\]]+)\] dim=0 apply=true ", log):
        pos = tuple(map(int, coords.split(",")))
        if pos in expected:
            if pos in seen:
                raise RuntimeError(f"duplicate offline publication at {pos}")
            seen.add(pos)
    if seen != expected:
        raise RuntimeError(f"no offline publication at {sorted(expected - seen)}")


def chest_count(wait, a, h, pos, name):
    text = wait(rf"{a}, {h+1}, {pos} has the following block data: (.*)")[1]
    total = 0
    for entry in re.findall(r"\{[^{}]*\}", text):
        if f'id: "{name}"' not in entry:
            raise RuntimeError(f"unexpected chest stack {entry}")
        count = re.search(r"count: (\d+)", entry)
        total += int(count[1]) if count else 1
    return total


def belt_counts(wait, a, h, z):
    belts = wait(r"belts (\d+): *(.*)")
    stacks = {}
    for key, count in re.findall(r"([\w:]+) x(\d+)", belts[2]):
        stacks[key] = stacks.get(key, 0) + int(count)
    if belts[1] != "1" or set(stacks) - {"minecraft:iron_ingot", "create:iron_sheet"}:
        raise RuntimeError(f"unexpected belt at {(a, h, z)}")
    return stacks


def stock(cmd, wait, press, supply=64):
    """Count each lane separately while frozen, including items still travelling."""
    x, y, z, n = press
    sites = [(x + 3 * (i % 2), y + 5 * (i // 2)) for i in range(n)]
    for a, h in sites:
        cmd(f"data get block {a} {h+1} {z-1} Items")
        cmd(f"data get block {a} {h+1} {z+5} Items")
        cmd(f"create_debug belts {a} {h} {z} {a} {h} {z+4}")
    result = []
    for a, h in sites:
        counts = []
        for pos, name in ((z - 1, "minecraft:iron_ingot"), (z + 5, "create:iron_sheet")):
            counts.append(chest_count(wait, a, h, pos, name))
        stacks = belt_counts(wait, a, h, z)
        if sum(counts) + sum(stacks.values()) != supply:
            raise RuntimeError(f"stock imbalance at {(a, h, z)}: {counts}, {stacks}")
        result.append(dict(source=counts[0], target=counts[1], belt=stacks))
    return result


def paired_stock(cmd, wait, press, supply, split=False, scarce=False):
    x, y, z, n = press
    result = []
    for i in range(n):
        a, h = x + 3 * (i % 2), y + 5 * (i // 2)
        counts = []
        outer, center = "minecraft:iron_ingot", "create:iron_sheet"
        if split:
            outer, center = center, outer
        for pos, item in ((z-1, outer), (z+11, outer), (z+5, center)):
            cmd(f"data get block {a} {h+1} {pos} Items")
            counts.append(chest_count(wait, a, h, pos, item))
        belts = []
        for start in (z, z+6):
            cmd(f"create_debug belts {a} {h} {start} {a} {h} {start+4}")
            belts.append(sum(belt_counts(wait, a, h, start).values()))
        if scarce:
            counts[2] -= 27 * 64 - (2 * supply - 1)
        if sum(counts) + sum(belts) != 2 * supply - int(split):
            raise RuntimeError(f"pair {(a,h,z)} lost balance: {counts}, {belts}")
        if split:
            result.append(dict(source=[counts[2]], target=sum(counts[:2]), outputs=counts[:2], belt=belts))
        else:
            result.append(dict(source=counts[:2], target=counts[2], belt=belts))
    return result


TICKETS = r"holding (\d+)(?: of max \d+)? chunks"


def verify_profile(cmd, wait, expected):
    cmd("create_debug factory")
    match = wait(r"factory profile=(\w+) save_delta=(\d) pipe_events=(\d) belts=(\w+) "
                 r"patched=(\d+) fallback=(\d+) skipped=(\d+)")
    name, save, pipes, belts, changed, fallback, skipped = match.groups()
    flag = "1" if expected == "efficient" else "0"
    if (name, save, pipes, belts) != (expected, flag, flag, "new"):
        raise RuntimeError(f"expected {expected} on new belts, got {match[0]}")
    if name == "standard" and any(map(int, [changed, fallback, skipped])):
        raise RuntimeError("standard profile performed optimized work")
    return dict(name=name, patched=int(changed), fallback=int(fallback), skipped=int(skipped))


def execute(proc, log, press, supply, gap=False, paired=False, split=False, scarce=False, route=None,
            profile=None, switch=False, resume=None):
    lines = queue.Queue()

    def consume():
        for line in proc.stdout:
            log.write(line)
            lines.put(line)
        lines.put(None)

    reader = threading.Thread(target=consume, daemon=True)
    reader.start()

    def cmd(text):
        proc.stdin.write(text + "\n")
        proc.stdin.flush()

    def wait(pattern):
        until = time.monotonic() + 360
        while (left := until - time.monotonic()) > 0:
            try:
                line = lines.get(timeout=left)
            except queue.Empty:
                raise TimeoutError(pattern) from None
            if line is None:
                raise RuntimeError(f"server ended before {pattern}")
            match = re.search(pattern, line)
            if match:
                return match
        raise TimeoutError(pattern)

    def sprint(ticks):
        cmd(f"tick sprint {ticks}")
        return float(wait(r"Sprint completed with .*?or ([0-9.]+) ms")[1])

    def stats():
        cmd("create_chunkload info")
        cmd("create_debug ledger")
        cmd("time query gametime")
        tickets = int(wait(TICKETS)[1])
        ledger = wait(r"ledger: checks (\d+), mismatches (\d+)")
        if int(ledger[2]):
            raise RuntimeError("belt ledger mismatch")
        return dict(tick=int(wait(r"game time is (\d+)")[1]), checks=int(ledger[1]), tickets=tickets)

    try:
        wait(r"Done \(")
        cmd("tick freeze")
        initial = stats()
        if resume is not None:
            if initial["tick"] != resume["tick"]:
                raise RuntimeError("restart at unexpected game time")
            cost = sprint(500)
            end = stats()
            if (end["tick"] != initial["tick"] + 500 or end["checks"] <= initial["checks"]
                    or not end["tickets"] or end["tickets"] != resume["tickets"]):
                raise RuntimeError(f"restart coverage changed {initial=} {end=}")
            end["stock"] = route_stock(cmd, wait, route, 1)
            active = verify_profile(cmd, wait, profile)
            cmd("save-all flush")
            wait("Saved the game")
            return dict(initial=initial, end=end, profile=active, mspt=cost)
        sprint(200)
        if route:
            build_route(cmd, sprint, route)
        if press:
            x, y, z, count = press
            for phase in range(3):
                for i in range(count):
                    a, h = x + 3 * (i % 2), y + 5 * (i // 2)
                    rig(cmd, a, h, z+6 if split else z, phase, supply, False, split)
                    if paired:
                        rig(cmd, a, h, z-6 if split else z, phase, supply, True, split)
                    if scarce and phase == 2:
                        for slot in range(27):
                            n = 64 if slot else 64 - (2 * supply - 1)
                            cmd(f"item replace block {a} {h+1} {z+5} container.{slot} with create:iron_sheet {n}")
                if phase < 2:
                    sprint(10)
        warm = stats()
        if warm["tick"] - initial["tick"] != (220 if press or route else 200):
            raise RuntimeError("unexpected warm-up length")
        samples = []
        if switch:
            windows = [100]
        elif route:
            windows = [600] * 3
        elif gap or split or scarce:
            # The two ticket changes happen only on a disposable save.
            windows = [600, 2400, 240]
        else:
            windows = [400] * 3
        expected = warm["tick"]
        for i, ticks in enumerate(windows):
            if gap and i:
                mode = "standard" if i == 1 else "always-active"
                cmd(f"create_chunkload mode {mode}")
                wait(f"Chunk loading mode {mode}")
            if route:
                x, y, z = route
                cmd(f"item replace block {x} {y+1} {z-1} container.0 with minecraft:iron_ingot 1")
            expected += ticks
            cost = sprint(ticks)
            state = stats()
            if state["tick"] != expected or state["checks"] <= warm["checks"]:
                raise RuntimeError("unexpected game time or inactive ledger")
            if gap and i == 1 and state["tickets"]:
                raise RuntimeError("Create did not release all tickets")
            if route:
                state["stock"] = route_stock(cmd, wait, route, i + 1, travelling=int(switch))
            if press and not (gap and i == 1):
                state["stock"] = (paired_stock(cmd, wait, press, supply, split, scarce) if paired
                                  else stock(cmd, wait, press, supply))
                if paired and i == 0 and any(not all(l["source"] + l["belt"]) for l in state["stock"]):
                    raise RuntimeError(f"inactive shared outlet: {state['stock']}")
                if gap and i == 0 and any(not lane["belt"] or not lane["source"]
                                           for lane in state["stock"]):
                    raise RuntimeError("missing input or travelling items before unload")
            samples.append(dict(state, ticks=ticks, mspt=cost))
        if press and any(lane["target"] == 0 for lane in samples[-1]["stock"]):
            raise RuntimeError("at least one press delivered no sheets")
        result = dict(initial=initial, warm=warm, samples=samples)
        if profile:
            result["profile"] = verify_profile(cmd, wait, profile)
        cmd("save-all flush")
        wait("Saved the game")
        return result
    finally:
        if proc.poll() is None:
            try:
                cmd("stop")
            except OSError:
                pass  # Server may already have closed its console.
            try:
                proc.wait(100)
            except subprocess.TimeoutExpired:
                proc.terminate()
                proc.wait(10)
        reader.join(5)


def run(args, dest, mode, resume=None):
    split = mode in ("split", "split-control")
    scarce = mode in ("scarce", "scarce-control")
    paired = mode == "paired" or split or scarce
    gap = mode in ("offline", "paired", "split", "scarce")
    route = getattr(args, "belt_route", None)
    switch = getattr(args, "switch_profile", False)
    if resume is None:
        prepare(args, dest)
    profile = {"base": "standard", "efficient": "efficient"}.get(mode)
    env = dict(os.environ, SUNRISE_HOME=str(args.home.resolve()), KUBACHE_FACTORY="new",
               KUBACHE_FACTORY_LEDGER="1", KUBACHE_MATH_SHADOW="0" if profile else "1",
               KUBACHE_FLOW_SERVER="1" if mode in ("transport", "route", "plan") else "0",
               KUBACHE_FLOW_ROUTE="1" if mode in ("route", "plan") else "0",
               KUBACHE_FLOW_EXEC="1" if mode == "plan" else "0",
               KUBACHE_SAVE_DELTA="1" if mode in ("incremental", "events", "plan") else "0",
               KUBACHE_PIPE_EVENTS="1" if mode in ("events", "plan") else "0",
               KUBACHE_MATH_LIVE="press" if mode == "live" else "0", KUBACHE_CREATE_PROBE="1",
               CREATE_DEBUG_LOG="probe.log", SUNRISE_STILL="1")
    env.pop("KUBACHE_FACTORY_PROFILE", None)
    if profile:
        env["KUBACHE_FACTORY_PROFILE"] = profile
    env.pop("KUBACHE_MATH_OFFLINE", None)
    if gap:
        env["KUBACHE_MATH_OFFLINE"] = "closed"
    if resume is not None:
        # Exercise the shipped counters without the timing probe. Keep both
        # legacy switches opposite to the profile to check explicit overrides.
        env["KUBACHE_CREATE_PROBE"] = "0"
        env["KUBACHE_PIPE_EVENTS"] = env["KUBACHE_SAVE_DELTA"] = "1" if mode == "base" else "0"
    command = [str(args.game.resolve()), "--resources", str(args.resources.resolve()),
               "--dedicated", "--nogui", "--port", "28744", "--world", "world"]
    check_profile = mode == "efficient" or "efficient" in getattr(args, "modes", ())
    log_name = "restart.log" if resume is not None else "server.log"
    with (dest / log_name).open("w", encoding="utf8", buffering=1) as log:
        with subprocess.Popen(command, cwd=dest, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, text=True, encoding="utf8", errors="replace") as proc:
            result = execute(proc, log, args.press, args.supply, gap, paired, split, scarce, route,
                             profile=profile if check_profile else None, switch=switch, resume=resume)
        if proc.returncode:
            raise RuntimeError(f"server exit {proc.returncode}")
    if resume is not None:
        (dest / "restart.json").write_text(json.dumps(result, indent=2), encoding="utf8")
        print(dest.name, "restarted", result["profile"], result["end"]["stock"], flush=True)
        return result
    probe = dest / "sunrise-mod-data/create/probe.log"
    text = probe.read_text(encoding="utf8")
    windows = reports(text)
    if not profile and not any("factory.shadow" in row for row in windows):
        raise RuntimeError("missing shadow timer, check build features")
    if mode in ("route", "plan") and not any("factory.route" in row for row in windows):
        raise RuntimeError("route observation is not running")
    if mode == "live" and not any("factory.live" in row for row in windows):
        raise RuntimeError("live mode is not running")
    if gap and not (split or scarce):
        result["drain"] = drain_cost(text)
    if route and mode == "plan" and not any(row.get("factory.route_executed", 0) > 0 for row in windows):
        raise RuntimeError("missing confirmed route execution")
    if route and mode in ("route", "plan"):
        if (not any("factory.route_matched" in row for row in windows)
                or any("factory.route_missed" in row for row in windows)):
            raise RuntimeError("isolated belt route did not confirm its forecast")
    result.update(mode=mode, press=args.press, supply=args.supply, probe=windows)
    if route:
        result["belt_route"] = route
    (dest / "result.json").write_text(json.dumps(result, indent=2), encoding="utf8")
    print(dest.name, [row["mspt"] for row in result["samples"]], flush=True)
    if gap:
        if not split:
            check_handoffs(text, args.press)
        if paired:
            x, y, z, n = args.press
            paired_text = "\n".join(line for line in text.splitlines() if line.endswith(" shared=2"))
            for offset in ((4, 6) if split else (0, 10)):
                check_handoffs(text, (x, y, z+offset, n))
                check_handoffs(paired_text, (x, y, z+offset, n))
            if split and any(sorted(row["outputs"]) != [args.supply - 1, args.supply] for row in result["samples"][-1]["stock"]):
                raise RuntimeError("unexpected shared input allocation")
            if not any("factory.shared_commits" in w for w in windows):
                raise RuntimeError("missing atomic shared handoff")
        for event in (("parked", "applied") if split or scarce else ("parked", "settled", "cache_hit", "applied")):
            if not any("factory.offline_" + event in row for row in windows):
                raise RuntimeError(f"missing offline {event}, inspect offline counters")
        if any(lane["target"] != args.supply * (2 if paired else 1) - int(split or scarce) for lane in result["samples"][-1]["stock"]):
            raise RuntimeError("offline press did not finish its batch")
    return result


def split_signature(result):
    """Compare both ends of the gap, including which funnel won the odd item."""
    samples = result["samples"]
    return [(s["tick"], s["stock"]) for s in (samples[0], samples[-1])]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("game", "resources", "home", "snapshot", "seeds", "eula", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--belt-route", type=int, nargs=3, metavar=("X", "Y", "Z"),
                        help="five aligned belts on a disposable copy, first controller in loaded air")
    parser.add_argument("--switch-profile", action="store_true",
                        help="stop with an ingot on the route, exchange base/efficient and verify both saves")
    parser.add_argument("--press", type=int, nargs=4, metavar=("X", "Y", "Z", "COUNT"),
                        help="COUNT presses (pairs in paired/split/scarce modes) in loaded air, two per layer")
    parser.add_argument("--supply", type=int, default=64, help="one to 64 iron ingots per control line")
    parser.add_argument("--modes", nargs="+", choices=("base", "efficient", "shadow", "transport", "route", "incremental", "events", "plan", "live", "offline", "paired", "split", "split-control", "scarce", "scarce-control"),
                        default=("base", "shadow", "live", "live", "shadow", "base"))
    args = parser.parse_args()
    if not 1 <= args.supply <= 64:
        parser.error("supply must be between 1 and 64")
    if args.press and args.press[3] < 1:
        parser.error("COUNT must be positive")
    modes = set(args.modes)
    if args.switch_profile and (not args.belt_route or sorted(args.modes) != ["base", "efficient"]):
        parser.error("--switch-profile requires --belt-route and --modes base efficient")
    if args.belt_route and (args.press or not modes <= {"base", "efficient", "shadow", "transport", "route", "incremental", "events", "plan"}):
        parser.error("use --belt-route without --press and with --modes base, efficient, shadow, transport, route, incremental, events or plan")
    if modes.intersection({"paired", "split", "split-control", "scarce", "scarce-control"}) and (
            not args.press or not 10 <= args.supply <= 16 or
            (modes != {"paired"} and not modes <= {"split", "split-control"} and not modes <= {"scarce", "scarce-control"})):
        parser.error("use paired alone, scarce-control/scarce or split-control/split with --press and --supply 10..16")
    if "offline" in args.modes and (not args.press or set(args.modes) != {"offline"}):
        parser.error("use --modes offline separately with --press")
    if "offline" in args.modes and not 10 <= args.supply <= 16:
        parser.error("offline scenario needs --supply 10..16 to span the unload interval")
    args.output.mkdir(parents=True)
    baseline = None
    for i, mode in enumerate(args.modes):
        result = run(args, args.output / f"{i}-{mode}", mode)
        signature = [(s["tick"], s["tickets"], s["checks"], s.get("stock"))
                     for s in [result["warm"], *result["samples"]]]
        if mode in ("split-control", "split", "scarce-control", "scarce"):
            signature = split_signature(result)
        if baseline is not None and signature != baseline:
            raise RuntimeError("runs differ in time, chunk tickets, ledger coverage or press stock")
        baseline = signature
    if args.switch_profile:
        verify_restart(args)


def verify_restart(args):
    from bench_factory_saves import compare, read_seeds, state

    seeds = read_seeds(args.seeds)
    dirs = [args.output / f"{i}-{mode}" for i, mode in enumerate(args.modes)]

    def check_saves(label):
        a, b = (state(d, seeds) for d in dirs)
        diff = compare(a, b)
        if diff:
            raise RuntimeError(f"{label}: {len(diff)} save differences, first {diff[:5]}")
        print(label, len(a[0]), "entities,", len(a[1]), "belt columns match", flush=True)
        return dict(chunks=len(seeds), entities=len(a[0]), belt_columns=len(a[1]), differences=len(diff))

    audit = {"in_flight": check_saves("in flight")}
    signature = None
    for dest, mode in zip(dirs, reversed(args.modes)):
        before = json.loads((dest / "result.json").read_text(encoding="utf8"))["samples"][-1]
        after = run(args, dest, mode, resume=before)
        if signature is not None and signature != after["end"]:
            raise RuntimeError("restart changed ledger coverage, time, tickets or stock")
        signature = after["end"]
    audit["delivered"] = check_saves("delivered")
    (args.output / "switch.json").write_text(json.dumps(audit, indent=2), encoding="utf8")


if __name__ == "__main__":
    benchlock.run_locked(main, "bench_factory_live")
