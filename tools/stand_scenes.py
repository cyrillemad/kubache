"""The factory stand's conservation scenes (tools/factory_stand.py `template ledger` and `ledger`).

One world holds every scene side by side, far from the world spawn (x 2000) so that a teleport away unloads
them all. Each scene is a module like bench_gears.py's factory module: a chest of iron ingots over a hopper
feeds an 8-long belt from x0 to x0+7 (driven by a creative motor at its start), and every belt crosses a chunk
border (x 2000 + 16 i). What leaves the belt ends in containers the stand counts; nothing is killed.

  press        the press turns ingots into sheets on the belt; the end into a hopper and a chest
  funnel       the end into an andesite funnel on a chest
  depot        the end onto a depot, a hopper under the depot into a chest
  tunnel       an andesite tunnel and a brass tunnel on the belt
  slicer       mid-flow a wrench takes the belt's last segment away (BeltSlicer); a floor of hoppers
               under the belt catches what falls
  contraption  a belt with items lying still on it (summoned item entities) is carried 2 blocks up by a
               mechanical piston, lands, then gets a motor and a sink and runs dry
  (all)        chunk unload and load: the player goes 4000 blocks away and back; restart: the game quits
               and opens the world again; both mid-flow, over every scene at once

At the end the stand waits until every count stops changing, then counts every container of every scene, the
item entities near them and (when the game has `create_debug belts`) what is still on belts.
"""
import json
import sys
import time

import bench_gears as bg

X0, Y0, Z0 = 1996, 200, 40          # first module's corner; x0 + 4 is a chunk border
STEP = 16                            # modules apart in x
FEED = 64                            # ingots in each feed chest (a press takes ~10 min for 192)
SCENES = ["press", "funnel", "depot", "tunnel", "slicer", "contraption"]
VIEW = (X0 + STEP * len(SCENES) // 2, Y0 + 3, Z0 - 8)   # where the player stands, looking +z


def corner(i):
    return X0 + STEP * i, Y0, Z0


def chest_items(item, count):
    slots, i = [], 0
    while count > 0:
        n = min(64, count)
        slots.append(f'{{Slot:{i}b,id:"{item}",count:{n}}}')
        count -= n
        i += 1
    return ",".join(slots)


def setb(ctl, x, y, z, block):
    ctl.cmd(f"setblock {x} {y} {z} {block}")


def base(ctl, x0, y0, z0, feed=True, motor=True):
    """Shafts at both ends of row a, the belt between them laid as a player does, the motor, the feed."""
    a = z0 + 1
    setb(ctl, x0, y0, a, "create:shaft[axis=z]")
    setb(ctl, x0 + 7, y0, a, "create:shaft[axis=z]")
    ctl.cmd("gamemode creative")
    hold(ctl, "create:belt_connector")
    bg.factory_belt(ctl, x0, y0, z0)
    check_belt(ctl, x0 + 3, y0, a)
    if motor:
        setb(ctl, x0, y0, a + 1, "create:creative_motor[facing=north]")
    if feed:
        setb(ctl, x0 + 1, y0 + 1, a, "minecraft:hopper[facing=down]")
        setb(ctl, x0 + 1, y0 + 2, a, f"minecraft:chest{{Items:[{chest_items('minecraft:iron_ingot', FEED)}]}}")
    return a


def hold(ctl, item):
    """`item` in the hand: given if the hotbar has none, then selected (stops the stand if it cannot)."""
    reply = ctl("select", item, check=False)
    if isinstance(reply, dict) and "error" not in reply:
        return
    # An emptied inventory puts the stack in hotbar slot 0; the client sees it a few ticks later.
    ctl.cmd("clear @s")
    ctl.cmd(f"give @s {item} 1")
    for _ in range(20):
        ctl("wait", 5)
        reply = ctl("select", item, check=False)
        if isinstance(reply, dict) and "error" not in reply:
            return
    sys.exit(f"cannot hold {item}: {reply}")


def check_belt(ctl, x, y, z):
    """Stops the stand when the belt the scene needs is not there."""
    b = json.dumps(ctl("block", x, y, z, check=False))
    if "create:belt" not in b:
        sys.exit(f"no belt at {x} {y} {z} after laying it: {b}")


def go(ctl, x, y, z):
    """Fly there as a spectator (nothing falls) and wait until the chunks around are loaded."""
    ctl.cmd("gamemode spectator")
    ctl.cmd(f"tp @s {x} {y} {z} 0 0")
    ctl("wait-ready", 300, check=False)
    ctl("wait", 20)


def stand(ctl, x, y, z):
    """Stand at x y z in creative, on a barrier (a creative player falls between a teleport and a click)."""
    go(ctl, x, y, z)
    ctl("command", f"setblock {int(x // 1)} {int(y // 1) - 1} {int(z // 1)} minecraft:barrier", check=False)
    bg.arrive(ctl, x, y, z)


def place_with(ctl, item, x, y, z, face):
    """Right-click face `face` of the block at x y z sneaking, holding `item` (a player placing it)."""
    ctl.cmd("gamemode creative")
    hold(ctl, item)
    reply = ctl("interact", x, y, z, face, "--sneak", check=False)
    if isinstance(reply, dict) and "error" in reply:
        sys.exit(f"placing {item} on {x} {y} {z} {face}: {reply}")
    return reply


def place_on_belt(ctl, item, x, y, z):
    """A tunnel over the belt segment at x y z: placed as a player does (`place` above the belt), else
    set with its default state. Returns how."""
    ctl.cmd("gamemode creative")
    hold(ctl, item)
    reply = ctl("place", x, y + 1, z, check=False)  # the held item: --item would read a bare path
    if isinstance(reply, dict) and "error" not in reply and "tunnel" in json.dumps(ctl("block", x, y + 1, z, check=False)):
        return {"item": item, "how": "place"}
    setb(ctl, x, y + 1, z, item)
    return {"item": item, "how": "setblock", "place_reply": reply}


def sink_hopper(ctl, x0, y0, a):
    setb(ctl, x0 + 8, y0, a, "minecraft:hopper[facing=east]")
    setb(ctl, x0 + 9, y0, a, "minecraft:chest[facing=west]")
    return [(x0 + 8, y0, a), (x0 + 9, y0, a)]


def build_scene(ctl, name, i):
    """Build scene `name` at slot i; returns its info: the containers to count, the seeded items."""
    x0, y0, z0 = corner(i)
    go(ctl, x0 + 3.5, y0, z0 - 0.5)
    info = {"name": name, "corner": [x0, y0, z0], "containers": [], "seeded": {"minecraft:iron_ingot": FEED},
            "belts": [[x0, y0, z0 + 1]]}
    if name == "contraption":
        a = z0 + 1
        # The piston under segment 3 with two poles below it; its motor waits off until the action.
        setb(ctl, x0, y0, a, "create:shaft[axis=z]")
        setb(ctl, x0 + 7, y0, a, "create:shaft[axis=z]")
        ctl.cmd("gamemode creative")
        hold(ctl, "create:belt_connector")
        bg.factory_belt(ctl, x0, y0, z0)
        check_belt(ctl, x0 + 3, y0, a)
        setb(ctl, x0 + 3, y0 - 1, a, "create:mechanical_piston[facing=up,axis_along_first=false]")  # shaft on z
        setb(ctl, x0 + 3, y0 - 2, a, "create:piston_extension_pole[facing=up]")
        setb(ctl, x0 + 3, y0 - 3, a, "create:piston_extension_pole[facing=up]")
        for s in range(8):
            ctl.cmd(f'summon item {x0 + s + 0.5} {y0 + 1.2} {a + 0.5} {{Item:{{id:"minecraft:iron_ingot",count:{FEED // 8}}}}}')
        info["seeded"] = {"minecraft:iron_ingot": FEED // 8 * 8}
        info["piston"] = [x0 + 3, y0 - 1, a]
        # Where its sink goes once it landed 2 blocks up.
        info["containers"] = [(x0 + 8, y0 + 2, a), (x0 + 9, y0 + 2, a)]
        info["belts"] = [[x0, y0 + 2, a]]
        return info
    a = base(ctl, x0, y0, z0)
    info["containers"].append((x0 + 1, y0 + 1, a))
    info["containers"].append((x0 + 1, y0 + 2, a))
    if name == "press":
        setb(ctl, x0 + 4, y0 + 2, a, "create:mechanical_press[facing=north]")
        setb(ctl, x0 + 4, y0 + 2, a + 1, "create:creative_motor[facing=north]")
        info["containers"] += sink_hopper(ctl, x0, y0, a)
    elif name == "funnel":
        # A belt funnel on segment 5 facing against the belt takes into the chest behind it (the new
        # core's funnel path, `FunnelOnBelt`); what it lets by ends in the sink. (A funnel on a chest
        # past the belt's end refuses the belt in both modes.)
        setb(ctl, x0 + 6, y0 + 1, a, "minecraft:chest[facing=west]")
        # The belt must be known below first, or the funnel turns back into a plain one.
        for _ in range(3):
            ctl("wait", 20)
            setb(ctl, x0 + 5, y0 + 1, a, "create:andesite_belt_funnel[facing=west,shape=retracted,powered=false]")
            ctl("wait", 5)
            got = ctl("block", x0 + 5, y0 + 1, a, check=False)
            if "belt_funnel" in json.dumps(got):
                break
        else:
            sys.exit(f"no belt funnel at {x0 + 5} {y0 + 1} {a}: {got}")
        info["containers"].append((x0 + 6, y0 + 1, a))
        info["containers"] += sink_hopper(ctl, x0, y0, a)
        info["funnel"] = [x0 + 5, y0 + 1, a]
    elif name == "depot":
        setb(ctl, x0 + 8, y0, a, "create:depot")
        setb(ctl, x0 + 8, y0 - 1, a, "minecraft:hopper[facing=east]")
        setb(ctl, x0 + 9, y0 - 1, a, "minecraft:chest[facing=west]")
        info["containers"] += [(x0 + 8, y0, a), (x0 + 8, y0 - 1, a), (x0 + 9, y0 - 1, a)]
    elif name == "tunnel":
        stand(ctl, x0 + 4.5, y0 + 1, z0 - 0.5)
        info["tunnels"] = [place_on_belt(ctl, "create:andesite_tunnel", x0 + 3, y0, a),
                           place_on_belt(ctl, "create:brass_tunnel", x0 + 5, y0, a)]
        info["containers"] += sink_hopper(ctl, x0, y0, a)
    elif name == "slicer":
        info["containers"] += sink_hopper(ctl, x0, y0, a)
        # The catch floor two below the belt (one air gap: a hopper right under a belt would pull from it).
        for x in range(x0 - 1, x0 + 10):
            setb(ctl, x, y0 - 2, a, "minecraft:hopper[facing=east]")
            info["containers"].append((x, y0 - 2, a))
        setb(ctl, x0 + 10, y0 - 2, a, "minecraft:chest[facing=west]")
        info["containers"].append((x0 + 10, y0 - 2, a))
        info["cut"] = [x0 + 7, y0, a]
    return info


def build_all(ctl):
    for line in bg.SETTINGS:
        ctl.cmd(line)
    ctl("command", "gamerule spawn_chunk_radius 0", check=False)
    ctl.cmd("gamemode creative")
    ctl.cmd("give @s minecraft:stick 1")
    ctl.cmd("give @s create:belt_connector 64")
    scenes = []
    for i, name in enumerate(SCENES):
        hold(ctl, "create:belt_connector")
        scenes.append(build_scene(ctl, name, i))
        print("built", name, flush=True)
    go(ctl, *VIEW)
    ctl("wait", 100)
    return {"scenes": scenes, "view": list(VIEW)}


def seeded_totals(meta):
    return {s["name"]: s["seeded"] for s in meta.get("scenes", [])}


# --- counting ---------------------------------------------------------------------------------------------

def _stacks(reply):
    """(item, count) pairs anywhere in a reply: dicts with an item id and a count."""
    out = []

    def walk(v):
        if isinstance(v, dict):
            item = v.get("item") or v.get("id")
            count = v.get("count", v.get("Count"))
            if isinstance(item, str) and isinstance(count, int):
                out.append((item if ":" in item else f"minecraft:{item}", count))
                return
            for w in v.values():
                walk(w)
        elif isinstance(v, list):
            for w in v:
                walk(w)
    walk(reply)
    return out


def count_containers(ctl, positions):
    totals, raw = {}, {}
    for x, y, z in positions:
        reply = ctl("container", x, y, z, check=False)
        raw[f"{x},{y},{z}"] = reply
        for item, c in _stacks(reply.get("items", reply) if isinstance(reply, dict) else reply):
            totals[item] = totals.get(item, 0) + c
    return totals, raw


def count_belts(ctl, scene):
    """What is still on the scene's belts, when the game has `create_debug belts` (stage 2), else None."""
    x0, y0, z0 = scene["corner"]
    ctl.cmd("gamerule send_command_feedback true")
    try:
        reply = ctl("command", f"create_debug belts {x0 - 1} {y0 - 4} {z0} {x0 + 10} {y0 + 4} {z0 + 2}", check=False)
    finally:
        ctl.cmd("gamerule send_command_feedback false")
    if not isinstance(reply, dict) or reply.get("success") is not True:
        return None
    totals = {}
    for line in reply.get("chat") or []:
        # "belts: minecraft:iron_ingot x12, create:iron_sheet x3" (glue/factory, create_debug belts)
        for part in line.split(":", 1)[-1].split(","):
            part = part.strip()
            if " x" in part:
                item, n = part.rsplit(" x", 1)
                if n.isdigit():
                    totals[item] = totals.get(item, 0) + int(n)
    return totals


def count_entities(ctl):
    reply = ctl("entities", 128, "item", check=False)
    totals = {}
    for item, c in _stacks(reply):
        totals[item] = totals.get(item, 0) + c
    return totals, reply


def count_all(ctl, meta):
    per, raw = {}, {}
    for s in meta["scenes"]:
        t, r = count_containers(ctl, [tuple(p) for p in s["containers"]])
        belts = count_belts(ctl, s)
        for item, c in (belts or {}).items():
            t[item] = t.get(item, 0) + c
        per[s["name"]] = t
        raw[s["name"]] = {"containers": r, "belts": belts}
    return per, raw


def merge_press(totals):
    """Ingots and sheets are one count for conservation (the press turns one into the other)."""
    return totals


# --- the run ----------------------------------------------------------------------------------------------

def by_name(meta, name):
    return next(s for s in meta["scenes"] if s["name"] == name)


def act_slicer(ctl, s):
    x, y, z = s["cut"]
    stand(ctl, x + 0.5, y, z - 1.5)
    hold(ctl, "create:wrench")
    return ctl("interact", x, y, z, "up", check=False)


def act_contraption_lift(ctl, s):
    x, y, z = s["piston"]
    go(ctl, x + 0.5, y + 2, z - 3.5)
    # A creative motor beside the piston drives it; the way it turns decides extend or retract: try one, then
    # the other.
    # The piston's shaft is on z: a motor south of it facing north, else north of it facing south (the other
    # way round).
    for dz, facing in ((1, "north"), (-1, "south")):
        ctl.cmd(f"setblock {x} {y} {z + dz} create:creative_motor[facing={facing}]")
        ctl("wait", 160)
        ctl.cmd(f"setblock {x} {y} {z + dz} air")
        ctl("wait", 40)
        b = ctl("block", x, y + 3, z, check=False)
        if "belt" in json.dumps(b):
            return {"lifted": True, "motor": facing}
    return {"lifted": False}


def act_contraption_run(ctl, s):
    """The landed belt gets a motor at its start and a sink at its end, and runs dry."""
    x0, y0, z0 = s["corner"]
    a = z0 + 1
    y = y0 + 2
    setb(ctl, x0, y, a + 1, "create:creative_motor[facing=north]")
    setb(ctl, x0 + 8, y, a, "minecraft:hopper[facing=east]")
    setb(ctl, x0 + 9, y, a, "minecraft:chest[facing=west]")


def wait_drained(ctl, meta, timeout_s=600, stable=4):
    """Poll the counts every 10 s until they stop changing `stable` times in a row."""
    last, same, t0, per = None, 0, time.time(), None
    while time.time() - t0 < timeout_s:
        ctl("wait", 200)
        per, raw = count_all(ctl, meta)
        if per == last:
            same += 1
            if same >= stable:
                return per, raw, True
        else:
            same = 0
        last = per
    return per, raw, False


def run_all(ctl, meta, relaunch):
    """Events over the copy of the template, the drain, the counts. `relaunch()` quits the game and opens the
    same world again, returning the new control."""
    events, problems = [], []
    for line in bg.SETTINGS:
        ctl.cmd(line)
    go(ctl, *meta["view"])
    ctl("wait", 100)
    events.append(("slicer", act_slicer(ctl, by_name(meta, "slicer"))))
    lift = act_contraption_lift(ctl, by_name(meta, "contraption"))
    events.append(("contraption lift", lift))
    if not lift.get("lifted"):
        problems.append("contraption: the piston did not lift the belt")
    go(ctl, *meta["view"])
    ctl("wait", 60)
    # Chunk unload and load: 4000 blocks away for 20 s, back.
    vx, vy, vz = meta["view"]
    ctl.cmd(f"tp @s {vx - 4000} {vy} {vz}")
    ctl("wait", 400)
    events.append(("unloaded", ctl("status", check=False).get("chunks")))
    go(ctl, *meta["view"])
    ctl("wait", 100)
    # Restart mid-flow.
    ctl = relaunch()
    for line in bg.SETTINGS:
        ctl.cmd(line)
    events.append(("restarted", True))
    go(ctl, *meta["view"])
    if lift.get("lifted"):
        ctl.cmd("gamemode creative")
        act_contraption_run(ctl, by_name(meta, "contraption"))
        ctl.cmd("gamemode spectator")
    per, raw, drained = wait_drained(ctl, meta)
    if not drained:
        problems.append("the counts were still changing after 10 minutes")
    # Something must have flowed: a scene whose feed still holds everything proves nothing.
    for sc in meta["scenes"]:
        feed = [tuple(p) for p in sc["containers"][:2]] if sc["name"] != "contraption" else []
        if feed:
            t, _ = count_containers(ctl, feed)
            if sum(t.values()) >= sum(sc["seeded"].values()):
                problems.append(f"{sc['name']}: nothing left its feed")
    ents, ent_raw = count_entities(ctl)
    return {"totals": per, "raw": raw, "entities": ents, "entities_raw": ent_raw, "events": events,
            "drained": drained, "problems": problems}
