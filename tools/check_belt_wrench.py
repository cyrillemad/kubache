"""Dismantle a belt by its different parts in a disposable, staged game.

Run python tools/check_belt_wrench.py --ctl <sunrise-ctl.exe>.
"""
import argparse
import tempfile
from pathlib import Path

from bench_gears import arrive
from benchlock import bench_lock
from motion_yard import ROOT, Rider, start

SHAFT = "create:shaft"
BELT = "create:belt"
CONNECTOR = "create:belt_connector"
Y = 181
LEFT, RIGHT = -2, 2


def scene(c):
    c("wait-for", "loaded", "--timeout", 240)
    if c("state").get("paused"):
        c("key", "esc", "tap")
    c.commands("time set 6000", "weather clear", "effect give @s minecraft:resistance 600 4 true",
               "tp @s 0.5 185 -2.5")
    c("wait", 40)
    c.cmd("fill -6 180 -6 6 180 7 minecraft:smooth_stone")
    arrive(c, .5, Y, -2.5)
    c("wait", 15)
    failures = []

    def click(x, *, sneak=False, mine=False):
        if sneak:
            c("key", "shift", "down")
            c("wait", 5)
        try:
            c("look-at", x + .5, Y + .5, .5)
            c("wait", 6)
            hit = c("state")["looking_at"]["block"]
            assert hit["pos"] == [x, Y, 0], hit
            if mine:
                c("mouse", "left", "down")
                try:
                    c("wait", 20)
                finally:
                    c("mouse", "left", "up")
            else:
                c("mouse", "right", "click")
        finally:
            if sneak:
                c("key", "shift", "up")
        c("wait", 12)

    def check(label, target, shafts=(LEFT, RIGHT), *, creative=False, mine=False):
        c.commands("clear @s", "kill @e[type=minecraft:item]",
                   "fill -2 181 0 2 181 0 minecraft:air",
                   "gamemode " + ("creative" if creative else "survival"))
        arrive(c, .5, Y, -2.5, "creative" if creative else "survival")
        for x in shafts:
            c.cmd(f"setblock {x} {Y} 0 {SHAFT}[axis=z]")
        c.cmd(f"item replace entity @s hotbar.0 with {CONNECTOR}")
        tool = "minecraft:diamond_pickaxe" if mine else "create:wrench"
        c.cmd(f"item replace entity @s hotbar.1 with {tool}")
        c("select", 1)
        c("wait", 10)
        click(shafts[0])
        click(shafts[-1])
        c("select", 2)
        c("wait", 10)
        before = c("block", target, Y, 0)
        assert before["block"] == BELT, before
        if target not in (shafts[0], shafts[-1]):
            assert ("part=pulley" if target in shafts else "part=middle") in before["state"], before
        base = c("inventory")["counts"]
        click(target, sneak=not mine, mine=mine)
        # Count loose drops too, so a shaft both given and dropped would fail.
        c.commands("tp @e[type=minecraft:item] @s")
        c("wait", 15)
        after = c("inventory")["counts"]
        gained = tuple(after.get(i, 0) - base.get(i, 0) for i in [CONNECTOR, SHAFT])
        blocks = {x: c("block", x, Y, 0)["block"] for x in range(LEFT, RIGHT + 1)}
        expected = {x: SHAFT if x in shafts and x != target else "minecraft:air" for x in blocks}
        want = (0, 0) if creative else (1, int(target in shafts))
        print(label, before["state"], "gained (belt, shaft)", gained, "expected", want,
              "world", blocks, flush=True)
        if gained != want or blocks != expected:
            failures.append(label)

    check("left", LEFT)
    check("right", RIGHT)
    check("middle", 0)
    check("pulley", 0, (LEFT, 0, RIGHT))
    check("beside pulley", 1, (LEFT, 0, RIGHT))
    check("adjacent shafts", 0, (0, 1))
    check("creative", LEFT, creative=True)
    check("pickaxe", RIGHT, mine=True)
    assert not failures, failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ctl", required=True, type=Path)
    parser.add_argument("--exe", type=Path, default=ROOT / "core/target/fast/kubache.exe")
    args = parser.parse_args()
    args.exe = args.exe.resolve()
    args.trace = False
    folder = Path(tempfile.mkdtemp(prefix="belt-wrench-", dir=ROOT / ".local"))
    print(folder, flush=True)
    c = Rider(args.ctl, folder / "ctl.sock")
    try:
        start(c, folder, args, "--offscreen", "--test-terrain", "--world", "BeltWrench",
              "--creative", "--seed", "1234", "--render-distance", "4")
        scene(c)
    finally:
        c("quit", check=False)


if __name__ == "__main__":
    with bench_lock("belt wrench drops", mode="shared", game=True):
        main()
