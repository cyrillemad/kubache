#!/usr/bin/env python3
"""Frame-time benchmark of Create kinetics on Sunrise: a cube of N cogwheels, spinning and still.

The scene is a solid cube of `create:cogwheel[axis=y]`. Horizontal neighbours mesh (alternating
direction), vertical neighbours share the axis, so one creative motor under a corner drives all of it.
It is built high above the world spawn of seed 1234 (the same place as Sunrise's own stress scenes,
tools/stress_scenes.py) and the camera, in spectator mode, looks at it along +Z with sky behind,
so terrain barely contributes to the frame.

For every size the script measures:
  * spin  - motor in place: every cog is a turning part (the host's per-frame CPU path);
  * still - motor removed: the same blocks, not turning (cached draws).
Size 0 is the empty-sky baseline.

Usage (game installed by the Sunrise launcher, create-sunrise built into the instance):

    sunrise-ctl launch --world kubache-bench --seed 1234 --wait
    python tools/bench_gears.py --sizes 0,1000,10000,50000 --seconds 10

Results: bench-results/gears-<UTC time>/ with one raw JSON reply per run and summary.md.
"""
import argparse
import datetime as dt
import json
import math
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# Above the spawn of seed 1234, as in Sunrise's tools/stress_scenes.py.
ORIGIN_X, ORIGIN_Z = -520, 40
BASE_Y = 250  # a 37-high cube stays under the build limit (y 319)
# Gap between the camera and the cube's front face, in blocks.
GAP = 6
COG = "create:cogwheel[axis=y]"
MOTOR = "create:creative_motor[facing=up]"
SETTINGS = [
    "gamerule send_command_feedback false",
    "gamerule advance_time false",
    "gamerule advance_weather false",
    "gamerule spawn_mobs false",
    "time set 6000",
    "weather clear",
    "gamemode spectator",
]


class Ctl:
    def __init__(self, exe, socket=None):
        path = Path(exe)
        exe = str(path.resolve()) if path.exists() else exe  # Windows' CreateProcess wants a real path
        self.base = [exe] + (["--socket", socket] if socket else [])

    def __call__(self, *args, check=True):
        out = subprocess.run(
            self.base + [str(a) for a in args], capture_output=True, encoding="utf-8"
        )
        line = out.stdout.strip().splitlines()[-1] if out.stdout.strip() else "{}"
        try:
            reply = json.loads(line)
        except json.JSONDecodeError:
            reply = {"raw": out.stdout, "stderr": out.stderr}
        if check and (out.returncode != 0 or (isinstance(reply, dict) and "error" in reply)):
            sys.exit(f"sunrise-ctl {' '.join(map(str, args))} failed ({out.returncode}): {out.stdout}{out.stderr}")
        return reply

    def cmd(self, text):
        """Run a command and stop when the game refused it. A no-op (a rule already set, a fill
        that changed nothing) is not a refusal."""
        reply = self("command", text)
        if isinstance(reply, dict) and reply.get("success") is False:
            chat = " ".join(reply.get("chat") or [])
            if text == "clear @s" and "No items were found on player" in chat:
                return reply  # A fresh player already has an empty inventory.
            if not any(t in chat for t in ("already", "No blocks were filled", "Could not set the block", "No entity was found")):
                sys.exit(f"command refused: {text}\n{reply}")
        return reply


def cube_side(n):
    """Edge of the smallest cube holding at least n cogs (n=0 -> 0)."""
    return 0 if n <= 0 else math.ceil(round(n ** (1 / 3), 6))


def cube_box(side):
    """(x0, y0, z0, x1, y1, z1) of a cube of `side` centred on the camera's line of sight."""
    x0 = ORIGIN_X - side // 2
    z0 = ORIGIN_Z + GAP + side  # farther cubes for bigger sizes keep the whole cube in view
    return x0, BASE_Y, z0, x0 + side - 1, BASE_Y + side - 1, z0 + side - 1


def camera(side):
    """Player feet position and pitch so the eye sits at the cube's middle height."""
    eye_y = BASE_Y + (side / 2 if side else 8)
    return ORIGIN_X + 0.5, eye_y - 1.62, ORIGIN_Z + 0.5


# Large water wheels: a k x k x k lattice, 3 blocks apart across the axis (their 3x3 rim), touching
# along it (extensions). One creative motor per line drives it from the front.
WHEEL = "create:large_water_wheel[axis=z]"
WHEEL_MOTOR = "create:creative_motor[facing=south]"


def wheel_side(n):
    return cube_side(n)


def wheel_box(k):
    """(x0, y0, z0, x1, y1, z1) of the wheel centres' lattice; centres sit 3 apart in x and y."""
    w = 3 * k
    x0 = ORIGIN_X - w // 2 + 1
    z0 = ORIGIN_Z + GAP + w
    return x0, BASE_Y + 1, z0, x0 + 3 * (k - 1), BASE_Y + 1 + 3 * (k - 1), z0 + k - 1


def wheel_lines(k):
    x0, y0, z0, x1, y1, z1 = wheel_box(k)
    for x in range(x0, x1 + 1, 3):
        for y in range(y0, y1 + 1, 3):
            yield x, y, z0, z1


def wheel_fill(ctl, k, block, motor):
    for x, y, z0, z1 in wheel_lines(k):
        ctl.cmd(f"fill {x} {y} {z0} {x} {y} {z1} {block}")
        if motor is not None:
            ctl.cmd(f"setblock {x} {y} {z0 - 1} {motor}")


# Factory: a k x k x k grid of production modules. Each module (corner x0 y0 z0, the camera looking
# +Z at it) holds:
#   row A (z0+1): an 8-long belt fed from a chest through a hopper, a press over it turning iron
#                 ingots into sheets, a hopper and chest catching what falls off its end;
#                 a basin with a mixer over it at x0+11;
#   row B (z0+4): a drive train from a motor at x0-1: encased shaft, shaft, gearbox (a drill north of
#                 it, a saw south), clutch, large cogwheel, cogwheel, gearshift, shaft, encased fan;
#                 a millstone at x0+11 driven from below.
# Belts are laid as a player lays them (a belt connector between two shafts), which needs creative.
MODULE = (14, 5, 7)  # spacing in x, y, z


def factory_modules(k):
    """Corners (x0, y0, z0) of a k x k x k grid of modules in front of the camera."""
    sx, sy, sz = MODULE
    left = ORIGIN_X - (sx * k) // 2 + 1
    for i in range(k):
        for j in range(k):
            for m in range(k):
                yield left + sx * i, BASE_Y + 1 + sy * j, ORIGIN_Z + GAP + sz * m


def factory_box(k):
    """The box every module of a k-grid fits in, with a block of margin."""
    corners = list(factory_modules(k))
    xs = [c[0] for c in corners]
    ys = [c[1] for c in corners]
    zs = [c[2] for c in corners]
    return min(xs) - 2, min(ys) - 1, min(zs) - 1, max(xs) + 12, max(ys) + 4, max(zs) + 6


IRON = ",".join(f'{{Slot:{i}b,id:"minecraft:iron_ingot",count:64}}' for i in range(27))


def factory_blocks(x0, y0, z0):
    """(x, y, z, block) of one module, its belt aside (`factory_belt`)."""
    a, b = z0 + 1, z0 + 4
    return [
        (x0, y0, a, "create:shaft[axis=z]"),
        (x0 + 7, y0, a, "create:shaft[axis=z]"),
        (x0 + 1, y0 + 1, a, "minecraft:hopper[facing=down]"),
        (x0 + 1, y0 + 2, a, f"minecraft:chest{{Items:[{IRON}]}}"),
        (x0 + 4, y0 + 2, a, "create:mechanical_press[facing=north]"),
        (x0 + 8, y0, a, "minecraft:hopper[facing=east]"),
        (x0 + 9, y0, a, "minecraft:chest[facing=west]"),
        (x0 + 11, y0, a, "create:basin"),
        (x0 + 11, y0 + 2, a, "create:mechanical_mixer"),
        (x0, y0, b, "create:andesite_encased_shaft[axis=x]"),
        (x0 + 1, y0, b, "create:shaft[axis=x]"),
        (x0 + 2, y0, b, "create:gearbox[axis=y]"),
        (x0 + 2, y0, b - 1, "create:mechanical_drill[facing=north]"),
        (x0 + 2, y0, b + 1, "create:mechanical_saw[facing=south,axis_along_first=false,flipped=false]"),
        (x0 + 3, y0, b, "create:clutch[axis=x,powered=false]"),
        (x0 + 4, y0, b, "create:large_cogwheel[axis=x]"),
        (x0 + 5, y0, b, "create:cogwheel[axis=x]"),
        (x0 + 6, y0, b, "create:gearshift[axis=x,powered=false]"),
        (x0 + 7, y0, b, "create:shaft[axis=x]"),
        (x0 + 8, y0, b, "create:encased_fan[facing=east]"),
        (x0 + 11, y0, b, "create:millstone"),
        # Motors: the belt's start pulley, the press, the mixer, the drive train, the millstone.
        (x0, y0, a + 1, "create:creative_motor[facing=north]"),
        (x0 + 4, y0 + 2, a + 1, "create:creative_motor[facing=north]"),
        (x0 + 11, y0 + 3, a, "create:creative_motor[facing=down]"),
        (x0 - 1, y0, b, "create:creative_motor[facing=east]"),
        (x0 + 11, y0 - 1, b, "create:creative_motor[facing=up]"),
    ]


def factory_belt(ctl, x0, y0, z0):
    """Lay the module's belt from its start shaft to its end shaft, as a player does."""
    a = z0 + 1
    # A creative player falls between the teleport and the click: a barrier holds them in reach
    # (`factory_clear` takes it away with the module).
    ctl.cmd(f"setblock {x0 + 3} {y0 - 1} {z0 - 1} minecraft:barrier")
    # A /tp reaches the client a tick or two later and interact measures reach from the client's
    # position: move first, let it arrive, then click.
    arrive(ctl, x0 + 3.5, y0, z0 - 0.5)
    for x in (x0, x0 + 7):
        reply = ctl("interact", x, y0, a, "north", check=False)
        if "error" in reply:
            sys.exit(f"belt at {x0} {y0} {z0}: {reply}")


def arrive(ctl, x, y, z, gamemode="creative"):
    """Teleport and wait until the client stands there in `gamemode`: after a heavy tick (a large
    fill) the client can take many ticks to see either."""
    ctl.cmd(f"tp @s {x} {y} {z} 0 0")
    for i in range(100):
        state = ctl("state")
        eye = (state.get("player") or {}).get("eye") or [1e9] * 3
        if state.get("gamemode") == gamemode and abs(eye[0] - x) < 0.6 and abs(eye[2] - z) < 0.6:
            return
        if i % 10 == 9 and state.get("gamemode") != gamemode:
            # The client can miss a game mode change the server already made: the server then
            # answers "already" to it. Going through another mode sends it again.
            other = "survival" if gamemode != "survival" else "creative"
            ctl.cmd(f"gamemode {other}")
            ctl.cmd(f"gamemode {gamemode}")
        ctl("wait", 2)
    sys.exit(f"the player did not arrive at {x} {y} {z} in {gamemode}: {state}")


def factory_build(ctl, k):
    ctl.cmd("gamemode creative")
    ctl.cmd("clear @s")
    ctl.cmd("give @s create:belt_connector 64")
    ctl("select", 1)
    for x0, y0, z0 in factory_modules(k):
        for x, y, z, block in factory_blocks(x0, y0, z0):
            ctl.cmd(f"setblock {x} {y} {z} {block}")
        factory_belt(ctl, x0, y0, z0)
    ctl.cmd("gamemode spectator")


def factory_clear(ctl, k):
    fill_layers(ctl, factory_box(k), "air")
    ctl.cmd("kill @e[type=item]")


def server_profile(ctl, perf, seconds, out_stem):
    """Capture both sides for `seconds`, keep the server's summary beside the run, return MSPT."""
    # The capture stops by itself after `seconds`; its path is relative to the game's home.
    reply = ctl("profile", "start", "--seconds", round(seconds), check=False)
    ctl("wait", int(seconds * 20) + 40)
    homes = [Path(os.environ.get("SUNRISE_HOME", "")), ROOT / ".local" / "home"]
    path = next((h / reply["path"] for h in homes if reply.get("path") and (h / reply["path"]).exists()), None)
    if not path or not perf:
        print(f"  no server capture: start replied {reply}, sunrise-perf {perf}", file=sys.stderr)
        return None
    text = subprocess.run([perf, "summary", path, "--side", "server"],
                          capture_output=True, text=True).stdout
    out_stem.with_suffix(".server.txt").write_text(text)
    for line in text.splitlines():
        if "MSPT avg" in line:
            return float(line.split("MSPT avg")[1].split()[0])
    return None


def fill_layers(ctl, box, block):
    x0, y0, z0, x1, y1, z1 = box
    for y in range(y0, y1 + 1):  # one layer per fill stays under vanilla's 32768-block limit
        ctl.cmd(f"fill {x0} {y} {z0} {x1} {y} {z1} {block}")


def summarize(reply):
    """Pick frame figures out of a bench reply without assuming its exact layout."""
    flat = {}

    def walk(prefix, v):
        if isinstance(v, dict):
            for k, w in v.items():
                walk(f"{prefix}.{k}" if prefix else k, w)
        elif isinstance(v, (int, float)) and not isinstance(v, bool):
            flat[prefix] = v

    walk("", reply)  # per-frame lists (raw) are skipped: only scalars are kept
    keep = [k for k in flat if any(t in k.lower() for t in ("fps", "p50", "p99", "avg", "low"))]
    return {k: flat[k] for k in sorted(keep)}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ctl", default=shutil.which("sunrise-ctl") or "sunrise-ctl", help="path to sunrise-ctl")
    ap.add_argument("--socket", help="control endpoint (sunrise-ctl --socket)")
    ap.add_argument("--sizes", default="0,1000,10000,50000")
    ap.add_argument("--seconds", type=float, default=10)
    ap.add_argument("--settle", type=int, default=200, help="ticks to wait after building before measuring")
    ap.add_argument("--out", type=Path, default=ROOT / "bench-results")
    ap.add_argument("--label", default="", help="added to the result folder's name")
    ap.add_argument("--scene", choices=["cogs", "wheels", "factory"], default="cogs",
                    help="cogs: a cube of cogwheels; wheels: a lattice of large water wheels; "
                         "factory: a k x k x k grid of production modules (sizes count modules)")
    ap.add_argument("--perf", default=str(ROOT / "core" / "target" / "release" / "sunrise-perf"),
                    help="sunrise-perf, to read the server's side of a capture (factory scene)")
    args = ap.parse_args()

    ctl = Ctl(args.ctl, args.socket)
    ctl("wait-for", "loaded", "--timeout", "120")
    # Uncapped frames: VSync and the FPS cap would hide the difference (260 is "Unlimited").
    ctl("options-set", "enableVsync", "false")
    ctl("options-set", "maxFps", "260")
    # "afk" caps an idle game (no input for a minute) at 30 FPS: a benchmark is idle by design.
    ctl("options-set", "inactivityFpsLimit", "minimized")
    # A paused single-player game stops ticking: the server side and the capture would measure nothing.
    ctl("options-set", "pauseOnLostFocus", "false")
    if any(b.get("label") == "Back to Game" for b in ctl("screen").get("buttons") or []):
        ctl("key", "esc", "tap")
    for line in SETTINGS:
        ctl.cmd(line)
    # Mobs already in the world cost the server more than the scene itself.
    ctl.cmd("kill @e[type=!minecraft:player]")

    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    prefix = {"cogs": "gears", "wheels": "wheels", "factory": "factory"}[args.scene]
    out = args.out / (f"{prefix}-{args.label}-{stamp}" if args.label else f"{prefix}-{stamp}")
    out.mkdir(parents=True)
    rows = []

    if args.scene == "factory":
        perf = shutil.which(args.perf) or (args.perf if Path(args.perf).exists() else None)
        for n in [int(s) for s in args.sizes.split(",")]:
            k = cube_side(n)
            count = k ** 3
            if k:
                factory_build(ctl, k)
            x, y, z = camera(5 * k)
            ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
            ctl("wait", args.settle)
            name = f"{count:04d}-{'run' if k else 'empty'}"
            reply = ctl("bench", args.seconds, "raw")
            (out / f"{name}.json").write_text(json.dumps(reply, indent=1))
            fig = summarize(reply)
            fig["server.mspt_avg"] = server_profile(ctl, perf, args.seconds, out / name)
            fig["block_entities"] = ctl("status").get("block_entities")
            print(name, json.dumps(fig), flush=True)
            if k:
                factory_clear(ctl, k)
        print(f"\nwrote {out}")
        return

    for n in [int(s) for s in args.sizes.split(",")]:
        side = cube_side(n)
        count = side ** 3
        wheels = args.scene == "wheels"
        x, y, z = camera(3 * side if wheels else side)
        ctl.cmd(f"tp @s {x} {y:.2f} {z} 0 0")
        ctl("wait", 40)
        runs = [("spin", True), ("still", False)] if side else [("empty", False)]
        if side and wheels:
            wheel_fill(ctl, side, WHEEL, None)
        elif side:
            box = cube_box(side)
            fill_layers(ctl, box, COG)
            motor = f"{box[0]} {box[1] - 1} {box[2]}"
        for state, spinning in runs:
            if side and wheels:
                for lx, ly, lz0, _ in wheel_lines(side):
                    ctl.cmd(f"setblock {lx} {ly} {lz0 - 1} {WHEEL_MOTOR if spinning else 'air'}")
            elif side:
                ctl.cmd(f"setblock {motor} {MOTOR if spinning else 'air'}")
            ctl("wait", args.settle)
            reply = ctl("bench", args.seconds, "raw")
            name = f"{count:06d}-{state}"
            (out / f"{name}.json").write_text(json.dumps(reply, indent=1))
            fig = summarize(reply)
            rows.append((count, state, fig))
            print(name, json.dumps(fig), flush=True)
        if side and wheels:
            x0, y0, z0, x1, y1, z1 = wheel_box(side)
            fill_layers(ctl, (x0 - 1, y0 - 1, z0 - 1, x1 + 1, y1 + 1, z1), "air")
        elif side:
            fill_layers(ctl, cube_box(side), "air")

    keys = sorted({k for _, _, f in rows for k in f})
    md = [f"# Create gears benchmark {stamp}", "",
          f"seconds per run: {args.seconds}, settle: {args.settle} ticks", "",
          "| cogs | state | " + " | ".join(keys) + " |",
          "|---|---|" + "---|" * len(keys)]
    for count, state, f in rows:
        md.append(f"| {count} | {state} | " + " | ".join(f"{f[k]:.2f}" if k in f else "" for k in keys) + " |")
    (out / "summary.md").write_text("\n".join(md) + "\n")
    print(f"\nwrote {out}")


if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python -I` leaves the script's folder out
    from benchlock import run_locked  # one bench at a time on the machine (tools/benchlock.py)
    run_locked(main, "bench_gears", mode="measure")
