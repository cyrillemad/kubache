"""Run the MotionYard F5 comparison on two local clients, under benchlock --game."""
import argparse
import json
import os
import shutil
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from move_core_check import Rider, ROOT
from motion_link import guest_link


def start(who, directory, args, *options):
    directory.mkdir(parents=True, exist_ok=True)
    home = directory / "home"
    home.mkdir()
    shutil.copytree(ROOT / ".local/home/jars", home / "jars")
    (directory / "options.txt").write_text(
        'pauseOnLostFocus:false\nrenderDistance:9\nsimulationDistance:6\n'
        'tutorialStep:none\ninactivityFpsLimit:"minimized"\n', encoding="utf-8")
    env = dict(os.environ, SUNRISE_TEST_LOOPBACK="1", SUNRISE_NO_AUDIO="1",
               SUNRISE_LAUNCHER_NO_SELF_UPDATE="1", SUNRISE_HOME=str(home),
               SUNRISE_CONTROL=str(directory / "ctl.sock"), SUNRISE_LAUNCHER_HOME=str(home),
               XDG_DATA_HOME=str(home), XDG_CONFIG_HOME=str(home))
    if args.trace:
        env["SUNRISE_TEST_RIDER_TRACE"] = "1"
    subprocess.run([*who.base, "launch", "--game", args.exe, *options,
                    "--resources", ROOT / ".local/resources", "--game-dir", directory,
                    "--home", home], env=env, cwd=directory, check=True)


def measure_rail(folder, rail):
    """Track the vertical red cab edge in the fixed F5 views on straight track."""
    from PIL import Image

    edges = {}
    for role in ("seat", "stand"):
        values = {}
        for row in rail:
            if not (40 < row["x"] < 110 and row["speed"] > 9):
                continue
            path = folder / (row["file"] + "-" + role + ".png")
            if not path.is_file():
                continue
            with Image.open(path) as image:
                if image.size != (1280, 720):
                    raise RuntimeError("Cab edge measurement requires 1280 x 720 screenshots")
                line = image.crop((0, 268, 1280, 269)).convert("RGB")
                xs = range(467, -1, -1) if role == "seat" else range(531, 1280)
                for x in xs:
                    red, green, blue = line.getpixel((x, 0))
                    if red > 50 and red > 2.3 * green and blue < 55:
                        values[row["file"]] = x
                        break
                else:
                    raise RuntimeError(f"Cab edge missing in {path.name}")
        if not values:
            raise RuntimeError(f"No high-speed samples for {role}")
        edges[role] = values
        print(role, len(values), "samples, horizontal range",
              max(values.values()) - min(values.values()), "px", flush=True)
    (folder / "edges.json").write_text(json.dumps(edges, indent=2))


def run(host, guest, name, folder, pool, trace=False):
    def pair(prefix):
        # Readback stalls both clients. Take the rail photo during initial
        # acceleration, before the measured straight (45 < x < 110).
        if trace and prefix not in {"rail010", "arm019", "arm032", "arm042", "exit"}:
            host("wait", 6 if prefix.startswith("arm") else 4)
            return
        future = pool.submit(host, "screenshot", folder / (prefix + "-stand.png"))
        guest("screenshot", folder / (prefix + "-seat.png"))
        future.result()

    def sample():
        return {"host": host.player()["position"], "guest": guest.player()["position"]}

    for who in ("@s", name):
        host.commands(f"clear {who}", f"gamemode survival {who}",
                      f"effect give {who} minecraft:resistance 600 4 true",
                      f"effect give {who} minecraft:saturation 600 1 true")
    train, = host.trains()
    host.commands("tp @s 7.5 90 1.5 0 24", f"tp {name} 6.5 90 0.5 180 25")
    host("wait", 25)
    if abs(guest.player()["position"][1] - 89.9) > 0.025:
        guest.click(6.5, 90.25, -0.5)
    print("board", sample(), flush=True)
    if abs(guest.player()["position"][1] - 89.9) > 0.025:
        raise RuntimeError("The guest did not board")
    for client, yaw, pitch in ((host, 201, 24), (guest, 12, 23)):
        client("key", "f5", "tap")
        client("key", "f1", "tap")
        client("look", yaw, pitch)
    host("wait", 10)
    pair("parked")
    host.click(7.5, 90.75, 3.5)
    host("look", 201, 24)
    rail = []
    far = False
    for n in range(180):
        state = host.readout(train)
        row = {**state, **sample(), "file": f"rail{n:03}"}
        rail.append(row)
        if n % 10 == 0:
            print(n, row, flush=True)
        if state["stopped"] and state["x"] > 135:
            far = True
        if not far or state["stopped"] or n % 3 == 0:
            pair(row["file"])
        else:
            host("wait", 5)
        if far and state["stopped"] and state["x"] < 6:
            break
    (folder / "rail.json").write_text(json.dumps(rail, indent=2))
    if not far or not rail[-1]["stopped"] or rail[-1]["x"] >= 6:
        raise RuntimeError("No full return trip")
    guest("key", "shift", "tap")
    host("wait", 12)
    host.commands("tp @s 14.5 90 8.5 0 15")
    host("wait", 10)
    host.click(14.5, 90.75, 11.5)
    host("wait", 40)
    # STOP rounds to the nearest quarter-turn. Find the actual resting axis.
    for axis, stand, approach, seat, yaw in (
        ("X", "12.5 90 19.5 76 22", "7.5 90 19.5 90 45", (6.5, 90.25, 19.5), -75),
        ("Z", "10.5 90 21.5 166 22", "10.5 90 16.5 180 45", (10.5, 90.25, 15.5), 15),
    ):
        host.commands(f"tp @s {stand}", f"tp {name} {approach}")
        host("wait", 16)
        if abs(host.player()["position"][1] - 90) > 0.02:
            continue
        guest.click(*seat)
        guest("look", yaw, 25)
        if abs(guest.player()["position"][1] - 89.8125) < 0.02:
            break
    else:
        raise RuntimeError("Could not board the stopped bearing on either axis")
    print("arm", axis, sample(), flush=True)
    pair("before")
    turn = []
    for rpm in (6, 32, -32, 6):
        host.say(f"data merge block 10 87 19 {{ScrollValue:{rpm}}}")
        host("wait", 7)
        for i in range(15):
            row = {**sample(), "rpm": rpm, "file": f"arm{len(turn):03}"}
            turn.append(row)
            if i == 0:
                print(row, flush=True)
            pair(row["file"])
    (folder / "turn.json").write_text(json.dumps(turn, indent=2))
    # The last segment runs slowly enough to land near the axis.
    host("key", "space", "down")
    try:
        host("wait", 4)
        jump = sample()
    finally:
        host("key", "space", "up")
    pair("jump")
    host("wait", 18)
    land = sample()
    print("jump", jump, "land", land, flush=True)
    guest("key", "shift", "tap")
    host("wait", 15)
    host.commands("tp @s 10.5 90 7.5 180 4", f"tp {name} 8.5 90 7.5 180 4")
    host("wait", 18)
    pair("exit")
    after = sample()
    print("exit", after, flush=True)
    (folder / "transitions.json").write_text(json.dumps(
        {"jump": jump, "land": land, "exit": after}, indent=2))
    if jump["host"][1] <= 90.2:
        raise RuntimeError("The standing player did not leave the deck")
    if abs(land["host"][1] - 90) > 0.03:
        raise RuntimeError("The standing player missed the deck")
    if abs(after["guest"][0] - 8.5) > 0.03 or abs(after["guest"][2] - 7.5) > 0.03:
        raise RuntimeError("Guest still on the bearing")
    if any(abs(r["guest"][1] - 89.9) > 0.03 or abs(r["host"][1] - 90) > 0.03 for r in rail + turn):
        raise RuntimeError("Height changed, inspect series")
    if not trace:
        measure_rail(folder, rail)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--world", required=True, type=Path)
    parser.add_argument("--ctl", required=True, type=Path)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--trace", action="store_true", help="record camera poses with sparse photos")
    parser.add_argument("--rtt-ms", type=int, default=0, help="extra guest round trip on loopback")
    parser.add_argument("--jitter-ms", type=int, default=0, help="one-way delay variation")
    args = parser.parse_args()
    if not 0 <= args.rtt_ms <= 1000 or not 0 <= args.jitter_ms <= 500:
        parser.error("RTT must be 0..1000 ms and jitter 0..500 ms")
    args.exe = args.exe.resolve(strict=True)
    base = ROOT / ".local/f5"
    base.mkdir(exist_ok=True)
    folder = Path(tempfile.mkdtemp(dir=base))
    print(folder, flush=True)
    a, b = folder / "host", folder / "guest"
    shutil.copytree(args.world, a / "saves/MotionYard",
                    ignore=shutil.ignore_patterns("players", "session.lock", "*.dat_old"))
    host, guest = (Rider(args.ctl.resolve(strict=True), d / "ctl.sock") for d in (a, b))
    try:
        start(host, a, args, "--world", "MotionYard", "--creative", "--seed", "1234")
        # The alpha build may have the optional menu mod. Only the disposable
        # copy may be opened without that specific title-screen extension.
        for _ in range(120):
            screen = host("screen", check=False)
            menu = screen.get("menu") or {}
            if isinstance(menu, dict) and menu.get("mode") == "missing-mods":
                if [x.get("mod") for x in menu["missing"]] != ["slim_title"]:
                    raise RuntimeError("Unexpected missing world mods")
                host("click-button", "Open Without a Backup")
                break
            if screen.get("screen") in ("playing", "pause"):
                break
            time.sleep(0.25)
        host("wait-for", "loaded", "--timeout", 240)
        if host("state").get("paused"):
            host("key", "esc", "tap")
        lan = host("lan", "open", "0", "commands")
        start(guest, b, args)
        with guest_link(lan["port"], args.rtt_ms, args.jitter_ms) as port:
            guest("connect", f"localhost:{port}")
            guest("wait-for", "loaded", "--timeout", 160)
            name = guest("state").get("server", {}).get("name") or guest("status")["server"]["name"]
            with ThreadPoolExecutor(2) as pool:
                run(host, guest, name, folder, pool, args.trace)
    finally:
        for client in (guest, host):
            client("quit", check=False)


if __name__ == "__main__":
    main()