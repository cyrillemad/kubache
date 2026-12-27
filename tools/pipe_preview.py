"""Check Create pipe and connected block prediction with two disposable clients under benchlock --game.

Run after staging the fast build. The host cannot receive the guest click until
the predicted screenshot has been saved. Requires Pillow and the default assets.
Use --rtt-ms to vary the delay outside the held click.
"""
import argparse
import tempfile
from pathlib import Path
from threading import Event

from PIL import Image

from motion_link import guest_link
from motion_yard import ROOT, Rider, start

PIPE = "create:fluid_pipe"
AIR = "minecraft:air"


def copper_pixels(path):
    # The gray floor and blue sky leave only the pipes in this color range.
    with Image.open(path) as image:
        pixels = iter(image.convert("RGB").tobytes())
        return {i for i, (r, g, b) in enumerate(zip(pixels, pixels, pixels))
                if r > g + 18 and g > b + 4}


def compare(folder, label):
    predicted = copper_pixels(folder / f"{label}-predicted.png")
    confirmed = copper_pixels(folder / f"{label}-confirmed.png")
    missing = len(confirmed - predicted)
    extra = len(predicted - confirmed)
    print(label, "confirmed copper pixels", len(confirmed), "missing", missing, "extra", extra)
    # Block-breaking particles add copper in front of the floor for a few frames.
    assert confirmed and missing <= .005 * len(confirmed), label
    assert label == "remove" or extra <= .005 * len(confirmed), label


def check(host, guest, folder, upstream, label, pos, placing=True, reject=False):
    x, y, z = pos
    before, after = (AIR, PIPE) if placing else (PIPE, AIR)
    guest("look-at", x + .5, y if placing else y + .5, z + .5)
    guest("wait", 6)
    hit = guest("state")["looking_at"]["block"]
    assert hit["pos"] == [x, y - int(placing), z], hit
    assert not placing or hit["face"] == "up", hit
    guest("screenshot", folder / f"{label}-before.png")
    upstream.clear()
    try:
        guest("mouse", "right" if placing else "left", "click")
        guest("wait", 1)
        guest("screenshot", folder / f"{label}-predicted.png")
        predicted = guest("block", *pos)["block"]
        remote = host("block", *pos)["block"]
        print(label, "guest", predicted, "host", remote, flush=True)
        assert (predicted, remote) == (after, before)
        if reject:
            # Race the held click with an authoritative change at the same position.
            after = "minecraft:stone"
            host.cmd(f"setblock {x} {y} {z} {after}")
            host("wait", 5)
    finally:
        upstream.set()
    # Let the last breaking particles disappear from the reference mask.
    guest("wait", 24 if placing else 48)
    guest("screenshot", folder / f"{label}-confirmed.png")
    for client in (host, guest):
        assert client("block", *pos)["block"] == after


def compare_connected(folder, label, phase="predicted"):
    # The static walls fill the centre. Exclude distant clouds at the edges.
    def centre(phase):
        with Image.open(folder / f"{label}-{phase}.png") as image:
            w, h = image.size
            pixels = image.convert("RGB").tobytes()
            return b"".join(pixels[3 * (y*w + w//4):3 * (y*w + 3*w//4)]
                            for y in range(h//6, 5*h//6))

    before, predicted, confirmed = map(centre, ("before", phase, "confirmed"))
    changed = sum(abs(a - b) > 12 for a, b in zip(before, confirmed))
    mismatch = sum(abs(a - b) > 12 for a, b in zip(predicted, confirmed))
    print(label, "changed channels", changed, phase, "mismatch", mismatch, flush=True)
    assert changed > 1000 and mismatch <= .01 * changed, label


def connected(host, guest, name, folder, upstream):
    """Match the predicted terrain to the settled image with no sky behind the blocks."""
    host.cmd("fill 0 180 12 20 189 12 minecraft:smooth_stone")
    host.cmd("fill 12 180 0 12 189 11 minecraft:smooth_stone")
    host.cmd(f"tp {name} 6.7 180 5 0 10")
    guest("wait", 20)
    for label, item, setup, pos, point in (
        ("tank", "fluid_tank", ["8 180 8 create:fluid_tank"], (8, 181, 8), (8.5, 181, 8.5)),
        ("tank-reject", "fluid_tank", ["8 180 8 create:fluid_tank"], (8, 181, 8), (8.5, 181, 8.5)),
        ("vault", "item_vault", ["8 180 8 create:item_vault[axis=z]"], (8, 180, 7), (8.5, 180, 7.5)),
        ("chute", "chute", ["8 180 8 create:chute", "8 181 8 minecraft:stone"],
         (8, 181, 7), (8.5, 181.5, 8)),
        ("funnel", "andesite_funnel", ["8 180 7 create:depot", "8 181 8 minecraft:stone"],
         (8, 181, 7), (8.5, 181.5, 8)),
        ("brass", "brass_funnel", ["8 180 7 create:depot", "8 181 8 minecraft:stone"],
         (8, 181, 7), (8.5, 181.5, 8)),
        ("vault-end", "item_vault", ["8 180 8 create:item_vault[axis=z]"], (8, 180, 7), (8.5, 180.5, 8)),
    ):
        host.cmd("fill 6 180 7 10 183 10 minecraft:air")
        guest("wait", 10)
        for block in setup:
            host.cmd("setblock " + block)
        host.cmd(f"item replace entity {name} hotbar.0 with create:{item} 64")
        guest("wait", 20)
        guest("look-at", *point)
        guest("wait", 6)
        hit = guest("state")["looking_at"]["block"]
        print(label, "hit", hit["pos"], hit["face"], flush=True)
        guest("screenshot", folder / f"{label}-before.png")
        upstream.clear()
        try:
            guest("mouse", "right", "click")
            guest("wait", 1)
            guest("screenshot", folder / f"{label}-predicted.png")
            local = guest("block", *pos)["block"]
            remote = host("block", *pos)["block"]
            print(label, "guest", local, "host", remote, flush=True)
            assert local == f"create:{item}" and remote == AIR, label
            if label == "tank-reject":
                host.cmd("setblock 8 181 8 minecraft:stone")
                host("wait", 5)
        finally:
            upstream.set()
        guest("wait", 26)
        guest("screenshot", folder / f"{label}-confirmed.png")
        expected = "create:" + item.replace("_funnel", "_belt_funnel")
        if label == "tank-reject":
            expected = "minecraft:stone"
        for client in (host, guest):
            actual = client("block", *pos)["block"]
            assert actual == expected, (label, actual, expected)
        if label == "tank-reject":
            # Build the same rejected result from scratch on the host. A stale
            # connection would leave the bottom tank without its top rim.
            host.cmd("fill 8 180 8 8 181 8 minecraft:air")
            guest("wait", 10)
            host.cmd("setblock 8 180 8 create:fluid_tank")
            host.cmd("setblock 8 181 8 minecraft:stone")
            guest("wait", 20)
            guest("screenshot", folder / "tank-reject-reference.png")


def main():
    folder = Path(tempfile.mkdtemp(prefix="pipe-", dir=ROOT / ".local"))
    print(folder, flush=True)
    build = ROOT / "core/target/fast"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rtt-ms", type=int, default=3, help="extra loopback round trip")
    parser.add_argument("--connected", action="store_true", help="also check multiblocks, chutes and funnels")
    args = parser.parse_args()
    args.exe = build / "kubache.exe"
    args.trace = False
    a, b = folder / "host", folder / "guest"
    host, guest = (Rider(build / "sunrise-ctl.exe", d / "ctl.sock") for d in (a, b))
    upstream = Event()
    upstream.set()
    try:
        start(host, a, args, "--world", "PipePreview", "--creative", "--seed", "1234")
        host("wait-for", "loaded", "--timeout", 240)
        if host("state").get("paused"):
            host("key", "esc", "tap")
        host.commands("gamerule advance_time false", "time set 6000", "weather clear",
                      "gamemode spectator", "tp @s 12.5 181 12.5")
        host("wait", 25)
        host.cmd("fill 0 179 0 20 179 20 minecraft:smooth_stone")
        host.cmd(f"setblock 8 180 8 {PIPE}")
        host.cmd(f"setblock 9 180 8 {PIPE}")
        lan = host("lan", "open", "0", "commands")
        start(guest, b, args)
        with guest_link(lan["port"], args.rtt_ms, 0, upstream=upstream) as port:
            guest("connect", f"localhost:{port}")
            guest("wait-for", "loaded", "--timeout", 160)
            name = guest("state").get("server", {}).get("name") or guest("status")["server"]["name"]
            host.commands(f"gamemode creative {name}", f"tp {name} 6.2 180 5.5 0 20",
                          f"item replace entity {name} hotbar.0 with {PIPE} 64")
            guest("wait", 45)
            guest("select", 1)
            guest("key", "f1", "tap")
            check(host, guest, folder, upstream, "bend", (8, 180, 7))
            check(host, guest, folder, upstream, "tee", (7, 180, 8))
            check(host, guest, folder, upstream, "remove", (8, 180, 7), placing=False)
            check(host, guest, folder, upstream, "straight", (6, 180, 8))
            check(host, guest, folder, upstream, "reject", (8, 180, 7), reject=True)
            if args.connected:
                connected(host, guest, name, folder, upstream)
    finally:
        for client in (guest, host):
            client("quit", check=False)
    for label in ("bend", "tee", "remove", "straight"):
        compare(folder, label)
    if args.connected:
        for label in ("tank", "vault", "chute", "funnel", "brass", "vault-end"):
            compare_connected(folder, label)
        compare_connected(folder, "tank-reject", phase="reference")


if __name__ == "__main__":
    main()
