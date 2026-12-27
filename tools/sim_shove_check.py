"""SIM-S4 shove: in-game check of moving colliders on a copy of the sim-rails template.

usage: python tools/sim_shove_check.py <exe dir> <tag>     # shared lock with game, ~5 min

Sunrise-ctl comes from core/target/release; the record goes to bench-results/sim-s0/shove-<tag>.json.

Line 50 of the copy: the train is taken apart, a seat goes on it with a pig seated, it is put
together again. Then
  A. the player stands on the train's deck, a cow stands on the track ahead, train 50 leaves:
     the player is carried, the pig rides, the cow is shoved; the stand-ins of trains 49 and 51
     (standing at home beside it) are sampled every 5 ticks and must not move;
  B. the player stands on track 60 ahead of train 60, which leaves: the player is shoved.
"""
import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
import bench_gears as bg  # noqa: E402
import factory_stand as fs  # noqa: E402
import sim_rails as sr  # noqa: E402
import sim_stand as ss  # noqa: E402

exe_dir, tag = Path(sys.argv[1]), sys.argv[2]
game = exe_dir / "kubache.exe"
ss.tools(ROOT / "core/target/release")
os.environ.setdefault("SUNRISE_HOME", str(fs.HOME))
os.environ["SUNRISE_CONTROL"] = str(ss.OUT / f"ctl-shove-{tag}-{fs.stamp()}.sock")
OUT = ss.OUT / f"shove-{tag}.json"


def check():
    world = f"sim-shove-{tag}-{fs.stamp()}"
    path = fs.copy_world("sim-rails", fs.SAVES, world)
    env = fs.game_env("old", False, probe=False)
    ctl, pids = ss.launch(game, world, env)
    rec = {"tag": tag, "exe": str(game)}

    def say(c):
        return sr.say(ctl, c)

    def pos(selector):
        r = say(f"data get entity {selector} Pos")
        if "[" not in r:
            return None
        inner = r[r.index("[") + 1:r.index("]")]
        return [round(float(v.strip().rstrip("d")), 3) for v in inner.split(",")]

    def feet():
        eye = ctl("state")["player"]["eye"]
        return [round(eye[0], 3), round(eye[1] - 1.62, 3), round(eye[2], 3)]

    def ref(i):
        return f"{sr.HOME + 2.5} {sr.Y + 1.5} {sr.line_z(i) + 0.5}"

    def within(i, r):
        t = say(f"execute positioned {ref(i)} if entity @e[type=create:carriage_contraption,distance=..{r:.4f}]")
        return "passed" in t.lower()

    def stand_distance(i):
        """The distance from line i's reference point to the nearest stand-in (to 1e-4)."""
        lo, hi = 0.0, 2.0
        if not within(i, hi):
            return None
        for _ in range(15):
            mid = (lo + hi) / 2
            lo, hi = (lo, mid) if within(i, mid) else (mid, hi)
        return round(hi, 4)

    def still(i, d):
        """Line i's stand-in is where it was: one within d + 0.01, none within d - 0.01."""
        return within(i, d + 0.01) and (d < 0.011 or not within(i, d - 0.01))

    def vehicle():
        n = say("execute if entity @e[tag=create.carriage_seat]")
        p = say("data get entity @e[tag=create.carriage_seat,limit=1] Passengers[0].id")
        return f"{n} | {p}"

    try:
        for line in bg.SETTINGS:
            ctl.cmd(line)
        x0, z0, x1, z1 = sr.home_box()
        ctl("command", f"forceload add {x0} {z0} {x1} {z1}", check=False)
        for bx0, bz0, bx1, bz1 in sr.track_boxes()[:2]:
            ctl("command", f"forceload add {bx0} {bz0} {bx1} {bz1}", check=False)
        bg.arrive(ctl, sr.HOME + 20, sr.Y + 6, sr.line_z(50) + 0.5)
        ctl("wait", 100)
        z, b, y = sr.line_z(50), sr.HOME + 1, sr.Y
        rec["disassemble"] = say(f"create_debug station {sr.HOME} {y} {z + 1} disassemble")
        ctl("wait", 20)
        ctl.cmd(f"setblock {b + 2} {y + 2} {z} create:white_seat")
        ctl.cmd(f"summon minecraft:pig {b + 2.5} {y + 3.2} {z + 0.5} {{PersistenceRequired:1b}}")
        ctl("wait", 40)
        rec["pig_vehicle_before"] = vehicle()
        rec["stand_raw"] = say(f"execute positioned {ref(49)} run data get entity @e[type=create:carriage_contraption,limit=1,sort=nearest] Pos")
        rec["glue"] = say(f"create_debug glue {b} {y + 1} {z} {b + 3} {y + 2} {z}")
        rec["assemble"] = say(f"create_debug station {sr.HOME} {y} {z + 1} assemble")
        ctl("wait", 20)
        rec["exit"] = say(f"create_debug station {sr.HOME} {y} {z + 1} exit")
        ctl("wait", 40)
        rec["pig_after_assembly"] = pos(f"@e[type=minecraft:pig,limit=1]")
        rec["pig_vehicle_after_assembly"] = vehicle()

        # A. on the deck (plank at b+1, top y+3), a cow on the track ahead.
        cow_x = sr.HOME + 30.5
        ctl.cmd(f"summon minecraft:cow {cow_x} {y + 1} {z + 0.5} {{PersistenceRequired:1b,NoAI:1b}}")
        bg.arrive(ctl, b + 1.5, y + 3.0, z + 0.5)
        ctl("wait", 10)
        dist = {i: stand_distance(i) for i in (49, 51)}
        rec["A_neighbour_distance"] = dist
        rec["A_player_before"] = feet()
        rec["A_pig_before"] = pos("@e[type=minecraft:pig,limit=1]")
        rec["A_cow_before"] = pos("@e[type=minecraft:cow,limit=1]")
        rec["A_go"] = say(f"create_debug station {sr.HOME} {y} {z + 1} go F50")
        samples = []
        for k in range(30):
            ctl("wait", 5)
            samples.append({"t": (k + 1) * 5, "player": feet(), "pig": pos("@e[type=minecraft:pig,limit=1]"),
                            "pig_vehicle": vehicle() if k % 10 == 9 else None,
                            "cow": pos("@e[type=minecraft:cow,limit=1]"),
                            **{f"n{i}_still": still(i, d) for i, d in dist.items() if d is not None}})
        rec["A_samples"] = samples
        rec["A_neighbour_moves"] = sum(1 for s in samples for k, v in s.items() if k.endswith("_still") and not v)

        # B. on track 60, ahead of its train.
        z6 = sr.line_z(60)
        bg.arrive(ctl, sr.HOME + 12.5, y + 1, z6 + 0.5)
        ctl("wait", 10)
        rec["B_player_before"] = feet()
        rec["B_go"] = say(f"create_debug station {sr.HOME} {y} {z6 + 1} go F60")
        rec["B_samples"] = []
        for k in range(20):
            ctl("wait", 5)
            rec["B_samples"].append({"t": (k + 1) * 5, "player": feet()})
    finally:
        ss.quit_own(ctl, pids)
        fs.drop_world(path)
    OUT.write_text(json.dumps(rec, indent=1), encoding="utf-8")
    print(json.dumps({k: v for k, v in rec.items() if not k.endswith("samples")}, indent=1))
    for s in rec["A_samples"][::3]:
        print("A", s)
    for s in rec["B_samples"][::3]:
        print("B", s)


fs.locked(f"sim-s4-shove: in-game {tag}", check, mode="shared", game=True)
