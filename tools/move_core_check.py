"""Two loopback clients on a train and a reversing bearing. Run under benchlock --game.

The world is copied before launch. Source worlds, game installations and other
control sockets are never used for commands. See docs/create-port/move-core-01.md.
"""
import argparse
import json
import math
import os
import re
import shutil
import statistics
import subprocess
import tempfile
from pathlib import Path

from bench_gears import Ctl, ROOT


class Rider(Ctl):
    def say(self, text):
        self("command", "gamerule send_command_feedback true")
        try:
            reply = self("command", text, check=False)
            return " ".join(reply.get("chat", []))
        finally:
            self("command", "gamerule send_command_feedback false")

    def commands(self, *commands):
        for text in commands:
            self("command", text, check=False)

    def click(self, x, y, z):
        self("look-at", x, y, z)
        self("wait", 5)
        self("mouse", "right", "click")
        self("wait", 12)

    def player(self):
        return self("state")["player"]

    def trains(self):
        text = self.say("create_debug station 0 0 0 trains")
        return {m[1]: part for part in text.split(";")
                if (m := re.search(r"\btrain (\d+) ", part))}

    def readout(self, train):
        data = self.trains()[train]
        return {"x": float(data.split(" at ")[1].split()[0]),
                "speed": float(data.split("speed ")[1].split()[0]),
                "stopped": "at-station" in data}


def launch(client, folder, args, *options):
    (folder / "options.txt").write_text(
        'pauseOnLostFocus:false\nrenderDistance:8\nsimulationDistance:6\n'
        'tutorialStep:none\ninactivityFpsLimit:"minimized"\n', encoding="utf-8")
    home = ROOT / ".local/home"
    env = dict(os.environ, SUNRISE_TEST_LOOPBACK="1", SUNRISE_NO_AUDIO="1",
               SUNRISE_LAUNCHER_NO_SELF_UPDATE="1", SUNRISE_HOME=str(home),
               SUNRISE_CONTROL=str(folder / "ctl.sock"))
    subprocess.run([*client.base, "launch", "--game", args.exe, *options,
                    "--resources", ROOT / ".local/resources", "--game-dir", folder,
                    "--home", home], env=env, cwd=folder, check=True)


def assemble(host, seated):
    host.commands("time set 6000", "weather clear", "gamemode creative",
                  "forceload add -8 492 300 508", "tp @s 5 150 497 0 30")
    host("wait", 60)
    host.commands("fill 0 149 496 296 154 502 air",
                  "fill 0 149 496 296 149 500 minecraft:stone",
                  "fill 0 150 500 296 150 500 create:track[shape=xo]",
                  "setblock 290 150 501 create:track_station")
    host("wait", 5)
    host.say("create_debug station 290 150 501 name F")
    host.commands("setblock 4 150 501 create:track_station")
    host.say("create_debug station 4 150 501 name S500")
    block = "create:red_seat" if seated else "minecraft:chest[facing=north]"
    host.commands("setblock 5 151 500 create:small_bogey[axis=x]",
                  "setblock 5 152 500 create:controls[facing=east]",
                  f"setblock 6 152 500 {block}",
                  "setblock 7 152 500 minecraft:oak_planks",
                  "setblock 8 151 500 create:small_bogey[axis=x]",
                  "setblock 8 152 500 create:controls[facing=west]",
                  "setblock 7 152 499 create:fluid_tank")
    host.say("create_debug glue 5 151 500 8 152 500")
    host.say("create_debug glue 7 152 499 7 152 500")
    host.commands("clear @s", "give @s minecraft:lava_bucket 1", "tp @s 7.5 152 496.5 0 30")
    host("wait", 15)
    host("select", "minecraft:lava_bucket", check=False)
    host.click(7.5, 152.5, 499)
    if "minecraft:lava" not in host.say("data get block 7 152 499"):
        raise RuntimeError("No lava in the train tank")
    before = set(host.trains())
    host.say("create_debug station 4 150 501 assemble")
    host("wait", 20)
    host.say("create_debug station 4 150 501 exit")
    train, = set(host.trains()) - before
    return train


def ride(host, guest, name, train, folder, seated):
    for who in ("@s", name):
        host.commands(f"clear {who}", f"gamemode survival {who}",
                      f"effect give {who} minecraft:resistance 900 4 true",
                      f"effect give {who} minecraft:saturation 900 1 true")
    host.commands("tp @s 7.5 153 500.5 -90 10", f"tp {name} 6.5 153 500.5 -90 10")
    host("wait", 40)
    if seated:
        if abs(guest.player()["position"][1] - 151.9) > 0.01:
            guest.click(6.5, 152.25, 500.5)
        if abs(guest.player()["position"][1] - 151.9) > 0.01:
            raise RuntimeError(f"Guest did not board the train seat: {guest.player()['position']}")
    players = {"host": host, "guest": guest}
    start = host.readout(train)["x"]
    offsets = {k: v.player()["position"][0] - start for k, v in players.items()}
    print(host.say("create_debug station 4 150 501 go F"), flush=True)
    samples = []
    for _ in range(180):
        host("wait", 5)
        row = host.readout(train)
        for k, client in players.items():
            p = client.player()
            row[k] = p["position"]
            row[k + "_ground"] = p["on_ground"]
        samples.append(row)
        if row["stopped"] and row["x"] - start > 250:
            break
        if len(samples) == 20 and row["x"] == start:
            break
    (folder / "samples.json").write_text(json.dumps(samples), encoding="utf-8")
    if not row["stopped"] or row["x"] - start < 250:
        raise RuntimeError("Train did not complete the route")
    # Read only after settling. Asynchronous player and train samples during
    # the journey must never be used to measure instantaneous relative drift.
    host("wait", 15)
    end = host.readout(train)
    if end["speed"] != 0 or not end["stopped"]:
        raise RuntimeError("Train left before the final reading")
    result = {"distance": end["x"] - start, "max_speed": max(r["speed"] for r in samples),
              "guest_seated": seated, "samples": len(samples)}
    for k, client in players.items():
        y = [r[k][1] for r in samples]
        result[k] = {"shift_x": client.player()["position"][0] - end["x"] - offsets[k],
                     "y_range": [min(y), max(y)],
                     "off_ground": sum(not r[k + "_ground"] for r in samples)}
    if seated:
        dismount(guest)
    return result


def dismount(guest):
    guest("key", "shift", "down", check=False)
    guest("wait", 5)
    guest("key", "shift", "up", check=False)
    guest("wait", 15)


def bearing(host, guest, name, folder):
    host.commands("gamemode creative @s", "clear @s", f"clear {name}",
                  "tp @s 275.5 161 509.5 180 20", "fill 273 159 503 280 166 510 air",
                  "fill 273 160 508 280 160 510 minecraft:stone",
                  "setblock 275 161 506 create:mechanical_bearing[facing=up]",
                  "fill 275 162 506 279 162 506 minecraft:oak_planks",
                  "setblock 279 163 506 create:red_seat",
                  "tp @s 275.5 161 509.5 180 20", f"tp {name} 279.5 161 508.5 180 -20")
    host("wait", 15)
    print(host.say("create_debug glue 275 162 506 279 163 506"), flush=True)
    guest.click(279.5, 163.25, 506.5)
    host.commands("setblock 275 160 506 create:creative_motor[facing=up]{ScrollValue:32}")
    host("wait", 20)
    if abs(guest.player()["position"][1] - 162.9) > 0.025:
        host.click(275.5, 161.5, 506.5)
    host("wait", 12)
    rows, turns = [], []
    for rpm in (32, -32):
        if rpm < 0:
            host.say("data merge block 275 160 506 {ScrollValue:-32}")
            host("wait", 2)
        angles = []
        for _ in range(60):
            guest("wait", 1)
            x, y, z = guest.player()["position"]
            angles.append(math.atan2(z - 506.5, x - 275.5))
            rows.append({"rpm": rpm, "pos": [x, y, z], "angle": angles[-1],
                         "radius": math.hypot(x - 275.5, z - 506.5)})
        turns.append(statistics.median(math.remainder(b - a, math.tau)
                                       for a, b in zip(angles, angles[1:])))
    (folder / "bearing.json").write_text(json.dumps(rows), encoding="utf-8")
    if turns[0] * turns[1] >= 0:
        raise RuntimeError("Bearing did not rotate in both directions")
    dismount(guest)
    return {"samples": len(rows), "max_radial_error": max(abs(r["radius"] - 4) for r in rows),
            "max_height_error": max(abs(r["pos"][1] - 162.9) for r in rows),
            "after_shift": guest.player()["position"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--ctl", type=Path, required=True)
    parser.add_argument("--seated", action="store_true", help="Seat the guest on the carriage")
    parser.add_argument("--world", type=Path, default=ROOT / ".local/game/saves/railworld")
    args = parser.parse_args()
    args.exe = args.exe.resolve(strict=True)
    if not (args.world / "level.dat").is_file():
        parser.error("Pass a railworld template with --world")
    base = ROOT / ".local/two-ride"
    base.mkdir(exist_ok=True)
    folder = Path(tempfile.mkdtemp(prefix="motion-", dir=base))
    print(folder, flush=True)
    a, b = folder / "host", folder / "guest"
    shutil.copytree(args.world, a / "saves/railworld")
    b.mkdir()
    host, guest = (Rider(args.ctl, d / "ctl.sock") for d in (a, b))
    result = {}
    try:
        launch(host, a, args, "--world", "railworld", "--creative")
        host("wait-for", "loaded", "--timeout", 240)
        if host("state").get("paused"):
            host("key", "esc", "tap")
        host.commands("gamerule send_command_feedback false")
        train = assemble(host, args.seated)
        lan = host("lan", "open", "0", "commands")
        launch(guest, b, args)
        guest("connect", f"localhost:{lan['port']}")
        guest("wait-for", "loaded", "--timeout", 120)
        name = guest("state").get("server", {}).get("name") or guest("status")["server"]["name"]
        result["train"] = ride(host, guest, name, train, folder, args.seated)
        print(result["train"], flush=True)
        result["bearing"] = bearing(host, guest, name, folder)
        print(result["bearing"], flush=True)
    finally:
        for client in (guest, host):
            client("quit", check=False)
        (folder / "result.json").write_text(json.dumps(result, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
