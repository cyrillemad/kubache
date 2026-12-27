"""Regression test for the empty-belt passenger bug. Run after building the game."""
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench_gears as bg
import launch_factory as factory
from benchlock import run_locked


def check_ride(ctl):
    ctl("wait-for", "loaded", "--timeout", 180)
    for command in bg.SETTINGS:
        ctl.cmd(command)
    ctl.cmd("gamemode creative")
    ctl.cmd("clear @s")
    ctl.cmd("give @s create:belt_connector 64")
    ctl("select", 1)
    x, y, z = next(bg.factory_modules(1))
    blocks = bg.factory_blocks(x, y, z)

    def place(prefix):
        for a, b, c, state in blocks:
            if state.startswith(prefix):
                ctl.cmd(f"setblock {a} {b} {c} {state}")

    place("create:shaft[axis=z]")
    motor = next(b for b in blocks if b[:3] == (x, y, z + 2))
    motor_pos = " ".join(map(str, motor[:3]))
    on = f"setblock {motor_pos} {motor[3]}"
    ctl.cmd(on)
    bg.factory_belt(ctl, x, y, z)
    ctl.cmd("gamemode spectator")
    ctl.cmd(f"tp @s {x + 4.5} {y + 2} {z - 2.5} 0 24")
    ctl("wait", 10)
    if ctl("block", x + 3, y, z + 1)["block"] != "create:belt":
        raise RuntimeError("Could not assemble the test belt")
    # Keep the passenger on the belt for the whole stop/restart sequence.
    ctl.cmd(f"summon minecraft:pig {x + 2.5} {y + .85} {z + 1.5} "
            '{attributes:[{id:"minecraft:movement_speed",base:0.0}],PersistenceRequired:1b}')

    def sample(delay):
        ctl("wait", delay)
        pigs = ctl("entities", 20, "pig")["entities"]
        if len(pigs) != 1:
            raise RuntimeError(f"Expected one passenger, got {pigs}")
        return pigs[0]["pos"][0]

    start, empty = sample(6), sample(32)
    ctl.cmd(f"setblock {motor_pos} air")
    stopped, still = sample(8), sample(22)
    ctl.cmd(on)
    restart = sample(32)
    place("minecraft:hopper[facing=down]")
    place("minecraft:chest{Items:")
    loaded = sample(35)
    ctl.cmd("gamerule send_command_feedback true")
    # What rides the belt: `create_debug belts` reads it in both factory modes (stage 2); older games only
    # have the controller's `Inventory` (the new core keeps it in the chunk, not in the block's data).
    inv = ctl("command", f"create_debug belts {x} {y} {z+1} {x+7} {y} {z+1}", check=False)
    if not (isinstance(inv, dict) and inv.get("success") is True):
        inv = ctl("command", f"data get block {x} {y} {z+1} Inventory.ids")
    print(f"x: {start}, {empty}, {stopped}, {still}, {restart}, {loaded}")
    if not (empty - start > .5 and abs(still - stopped) < .1 and
            restart - still > .5 and loaded - restart > .5 and "iron_ingot" in str(inv)):
        raise RuntimeError(f"Passenger failed empty, stop, restart or loaded phase: {inv}")
    print("PASS empty belt, stopped motor, restart, iron on belt")


def main():
    folder = Path(tempfile.mkdtemp(prefix="rider-", dir=factory.LOCAL))
    print(folder, flush=True)
    ctl = factory.launch(folder, factory.prepare(False), True)
    try:
        check_ride(ctl)
    finally:
        ctl("quit", check=False)


if __name__ == "__main__":
    run_locked(main, "belt_passenger", mode="shared", game=True)
