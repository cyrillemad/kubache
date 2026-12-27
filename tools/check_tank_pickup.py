"""Exercise survival tank pickup, replacement and the goggles in a disposable local world.

Stage the fast build first, then run python tools/check_tank_pickup.py --ctl <sunrise-ctl.exe>.
"""
import argparse
from pathlib import Path
import tempfile

from bench_gears import arrive
from benchlock import bench_lock
from motion_yard import ROOT, Rider, start

CAN = "createdieselgenerators:canister"
CAPACITY = 'minecraft:enchantments={"create:capacity":2}'
TARGET = (0, 181, 0)


def scene(c, folder):
    c("wait-for", "loaded", "--timeout", 240)
    if c("state").get("paused"):
        c("key", "esc", "tap")
    c.commands("time set 6000", "weather clear", "gamerule send_command_feedback true",
               "effect give @s minecraft:slow_falling 20 1 true", "tp @s 0.5 185 -1.5")
    c("wait", 40)
    c.cmd("fill -6 180 -6 6 180 7 minecraft:smooth_stone")
    c.cmd("gamemode survival")
    arrive(c, 0.5, 181, -1.5, "survival")
    c.cmd("item replace entity @s armor.head with create:goggles")
    c.cmd("item replace entity @s hotbar.0 with minecraft:diamond_pickaxe")
    c.cmd("item replace entity @s hotbar.1 with create:wrench")
    c.cmd("setblock 0 183 0 create:spout")

    def aim(slot, y):
        c("select", slot)
        c("look-at", 0.5, y, 0.5)
        c("wait", 7)
        hit = c("state")["looking_at"]["block"]
        assert hit["pos"] == [0, 180 if y == 181 else 181, 0], hit

    def place(item):
        aim(3, 181)
        c("mouse", "right", "click")
        c("wait", 10)
        assert c("block", *TARGET)["block"] == item
        assert item not in c("inventory")["counts"]

    def check(*expected):
        data = " ".join(c.cmd("data get block 0 181 0")["chat"])
        assert all(field in data for field in expected), data
        print("Verified", *expected, flush=True)

    def pickup(item, mine=False):
        aim(1 if mine else 2, 181.5)
        if mine:
            c("mouse", "left", "down")
            try:
                c("wait", 15)
            finally:
                c("mouse", "left", "up")
            c("wait", 12)
            c.cmd("tp @s 0.5 181 0.5")
            c("wait", 15)
            arrive(c, 0.5, 181, -1.5, "survival")
        else:
            c("key", "shift", "down")
            try:
                c("wait", 5)
                c("mouse", "right", "click")
                c("wait", 8)
            finally:
                c("key", "shift", "up")
        c("wait", 8)
        assert c("block", *TARGET)["block"] == "minecraft:air"
        assert c("inventory")["counts"].get(item) == 1
        print("Pickaxe" if mine else "Wrench", *c.cmd("data get entity @s Inventory")["chat"], flush=True)

    def screenshot(label):
        aim(2, 181.5)
        c("wait", 30)
        c("screenshot", folder / f"{label}.png")

    for fuel, amount, level in [("diesel", 737, 0), ("diesel", 4931, 2), ("gasoline", 6000, 2)]:
        c.cmd(f"item replace entity @s hotbar.2 with {CAN}" + (f"[{CAPACITY}]" if level else ""))
        place(CAN)
        if amount == 4931:
            screenshot("empty")
            pickup(CAN)
            place(CAN)
            check("CapacityEnchantment: 2", "Amount: 0")
        fluid = f"createdieselgenerators:{fuel}"
        for offset in range(0, amount, 1000):
            dose = min(amount - offset, 1000)
            c.cmd('data merge block 0 183 0 {SpoutTank:{Amount:%d,FluidName:"%s",ProcessingTicks:-1}}'
                  % (dose, fluid))
            c("wait", 30)
        expected = (f"CapacityEnchantment: {level}", f"Amount: {amount}", f'FluidName: "{fluid}"')
        check(*expected)
        screenshot(f"{fuel}-{amount}")
        pickup(CAN)
        place(CAN)
        check(*expected)
        pickup(CAN, mine=True)
        place(CAN)
        check(*expected)
        pickup(CAN)

    for item, air in [("create:copper_backtank", 477), ("create:netherite_backtank", 1043)]:
        c.cmd(f'item replace entity @s hotbar.2 with {item}[{CAPACITY},'
              f'minecraft:custom_data={{"create:backtank_air":{air}}}]')
        place(item)
        check("CapacityEnchantment: 2", f"Air: {air}")
        screenshot(item.split(":")[1])
        pickup(item)
        place(item)
        check("CapacityEnchantment: 2", f"Air: {air}")
        pickup(item)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ctl", required=True, type=Path)
    parser.add_argument("--exe", type=Path, default=ROOT / "core/target/fast/kubache.exe")
    args = parser.parse_args()
    args.exe = args.exe.resolve()
    args.trace = False
    folder = Path(tempfile.mkdtemp(prefix="tank-pickup-", dir=ROOT / ".local"))
    print(folder, flush=True)
    c = Rider(args.ctl, folder / "ctl.sock")
    try:
        start(c, folder, args, "--offscreen", "--test-terrain", "--world", "TankPickup",
              "--creative", "--seed", "1234", "--render-distance", "4")
        scene(c, folder)
    finally:
        c("quit", check=False)


if __name__ == "__main__":
    with bench_lock("tank pickup", mode="shared", game=True):
        main()
