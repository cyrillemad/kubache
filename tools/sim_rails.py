#!/usr/bin/env python3
"""SIM-S0 railway: LINES straight lines of LENGTH blocks, side by side, each with a home station and a
far station at its ends and one assembled train at home.

Built the way the TRAIN-02 check built its lines (RAIL-BUGS-02, 2026-12-15): track by `fill
create:track[shape=xo]`, stations by `setblock create:track_station` beside the track (the station finds
its track), a train of two small bogeys with controls at both ends glued by `create_debug glue` and
assembled by `create_debug station ... assemble`. At run time `create_debug station <home> go F<i>` gives
the train the schedule a player's schedule would (`conductor::set_schedule`): to the far station, wait 3 s,
back home. A round trip of 2 x LENGTH at the trains' top speed (28 m/s) takes a few minutes, longer than
a measurement.

The lines are built in the sky (y = Y) in segments of SEG blocks held by `/forceload` while they are
filled, the previous segment still loaded so the graph joins across. With LINES = 100 and LENGTH = 2000 the
railway has 200 000 blocks of track, 200 stations and 100 trains.
"""
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bench_gears as bg  # noqa: E402
import factory_stand as fs  # noqa: E402

RX0, RZ0 = -3000, -2000   # the lines' west end, the first line's z
Y = 200
LINES = 100
DZ = 3                    # line z = RZ0 + DZ * i; its stations at z + 1
LENGTH = 2000
SEG = 192                 # blocks of a fill segment (12 chunks long, 20 wide: under /forceload's 256)
HOME = RX0 + 4            # the home station's x; the train stands just east of it
FAR = RX0 + LENGTH - 8    # the far station's x


def line_z(i):
    return RZ0 + DZ * i


def home_box():
    """The forceload rectangle (x0, z0, x1, z1) holding every home station and train."""
    return RX0 - 16, RZ0 - 2, RX0 + 47, line_z(LINES - 1) + 3


def track_boxes():
    """Forceload rectangles (x0, z0, x1, z1) covering the whole network, each under /forceload's 256 chunks."""
    z0, z1 = RZ0 - 2, line_z(LINES - 1) + 3
    start = (RX0 - 16) >> 4 << 4  # chunk-aligned, so SEG blocks are 12 chunks
    return [(x, z0, min(x + SEG - 1, RX0 + LENGTH + 15), z1) for x in range(start, RX0 + LENGTH + 16, SEG)]


def say(ctl, text):
    """A command whose feedback we read (the bench keeps send_command_feedback off)."""
    ctl("command", "gamerule send_command_feedback true", check=False)
    r = ctl("command", text, check=False)
    ctl("command", "gamerule send_command_feedback false", check=False)
    return " ".join(r.get("chat") or []) if isinstance(r, dict) else str(r)


def fill_loaded(ctl, text, tries=60):
    """A fill into chunks a forceload is still loading: retry until they are."""
    for _ in range(tries):
        r = ctl("command", text, check=False)
        chat = " ".join(r.get("chat") or []) if isinstance(r, dict) else ""
        if r.get("success") is not False or "No blocks were filled" in chat:
            return r
        if "not loaded" not in chat and "loaded" not in chat:
            sys.exit(f"refused: {text}\n{r}")
        ctl("wait", 10)
    sys.exit(f"still not loaded: {text}")


def forceload(ctl, op, x0, x1):
    z0, z1 = RZ0 - 2, line_z(LINES - 1) + 3
    ctl("command", f"forceload {op} {x0} {z0} {x1} {z1}", check=False)


def build_lines(ctl):
    prev = None
    for sx in range(RX0, RX0 + LENGTH, SEG):
        ex = min(sx + SEG, RX0 + LENGTH) - 1
        forceload(ctl, "add", sx, ex)
        bg.arrive(ctl, (sx + ex) / 2, Y + 20, (RZ0 + line_z(LINES - 1)) / 2, gamemode="spectator")
        for i in range(LINES):
            z = line_z(i)
            fill_loaded(ctl, f"fill {sx} {Y} {z} {ex} {Y} {z} create:track[shape=xo]")
        if sx <= FAR <= ex:
            for i in range(LINES):
                ctl.cmd(f"setblock {FAR} {Y} {line_z(i) + 1} create:track_station")
            ctl("wait", 5)
            for i in range(LINES):
                say(ctl, f"create_debug station {FAR} {Y} {line_z(i) + 1} name F{i}")
        if prev:
            forceload(ctl, "remove", *prev)
        prev = (sx, ex)
        fs.log(f"rails: segment {sx}..{ex} filled")
    forceload(ctl, "remove", *prev)


def trains(ctl):
    text = say(ctl, "create_debug station 0 0 0 trains")
    return [p.strip() for p in text.split(";") if "train " in p]


def rig_train(ctl, i):
    z = line_z(i)
    b = HOME + 1
    ctl.cmd(f"setblock {HOME} {Y} {z + 1} create:track_station")
    say(ctl, f"create_debug station {HOME} {Y} {z + 1} name H{i}")
    ctl.cmd(f"setblock {b} {Y + 1} {z} create:small_bogey[axis=x]")
    ctl.cmd(f"setblock {b} {Y + 2} {z} create:controls[facing=east]")
    ctl.cmd(f"setblock {b + 1} {Y + 2} {z} minecraft:oak_planks")
    ctl.cmd(f"setblock {b + 2} {Y + 2} {z} minecraft:oak_planks")
    ctl.cmd(f"setblock {b + 3} {Y + 1} {z} create:small_bogey[axis=x]")
    ctl.cmd(f"setblock {b + 3} {Y + 2} {z} create:controls[facing=west]")
    g = say(ctl, f"create_debug glue {b} {Y + 1} {z} {b + 3} {Y + 2} {z}")
    a = say(ctl, f"create_debug station {HOME} {Y} {z + 1} assemble")
    return g, a


def template(game):
    world = f"tpl-sim-rails-{fs.stamp()}"
    env = fs.game_env("old", False, probe=False)
    import sim_stand as ss
    ctl, pids = ss.launch(game, world, env)
    try:
        for line in ("gamerule send_command_feedback false", "gamerule advance_time false",
                     "gamerule advance_weather false", "gamerule spawn_mobs false", "time set 6000"):
            ctl.cmd(line)
        t0 = time.time()
        build_lines(ctl)
        x0, z0, x1, z1 = home_box()
        ctl("command", f"forceload add {x0} {z0} {x1} {z1}", check=False)
        bg.arrive(ctl, HOME, Y + 10, (z0 + z1) / 2, gamemode="spectator")
        ctl("wait", 100)
        bad = []
        for i in range(LINES):
            g, a = rig_train(ctl, i)
            if ": true" not in a:
                bad.append((i, g, a))
        ctl("wait", 40)
        for i in range(LINES):
            say(ctl, f"create_debug station {HOME} {Y} {line_z(i) + 1} exit")
        listed = trains(ctl)
        fs.log(f"rails: {len(listed)} trains, {len(bad)} refused, {time.time() - t0:.0f} s; refused: {bad[:3]}")
        ctl("wait", 100)
        ctl("command", f"forceload remove {x0} {z0} {x1} {z1}", check=False)
        ctl("wait", 40)
    finally:
        ss.quit_own(ctl, pids)
    fs.write_template("sim-rails", fs.SAVES / world, game, {
        "kind": "sp", "lines": LINES, "length": LENGTH, "track_blocks": LINES * LENGTH,
        "stations": 2 * LINES, "trains": len(listed), "refused": len(bad),
        "forceload": [list(home_box())],
        "go": [[HOME, Y, line_z(i) + 1, f"F{i}"] for i in range(LINES)],
    })
