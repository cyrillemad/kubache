"""Run the fan-wash scenario on isolated local dedicated servers."""
import argparse
import json
from collections import Counter
from pathlib import Path
from statistics import median
import struct
from tempfile import TemporaryDirectory
from types import SimpleNamespace

import bench_factory_saves as saves
import benchlock
from kubache_lab import fan_wash
from kubache_lab.server import server


def read_items(run):
    root = run / "world/dimensions/minecraft/overworld/entities"
    data = saves.region_record(root, 8, -22)
    items = []
    for entity in data[b"Entities"][1][1]:
        if entity[b"id"][1] != b"minecraft:item":
            continue
        x, y, z = (struct.unpack(">d", v)[0] for v in entity[b"Pos"][1][1])
        if y >= 176:
            stack = entity[b"Item"][1]
            items.append((x, y, z, stack[b"id"][1].decode(),
                          int.from_bytes(stack[b"count"][1], "big", signed=True),
                          int.from_bytes(entity[b"Age"][1], "big", signed=True)))
    return sorted(items)


def compare(reference, current):
    old, new = reference["items"], current["items"]
    if old != new:
        raise ValueError(f"item delta: missing={(Counter(old)-Counter(new)).most_common(3)}, "
                         f"extra={(Counter(new)-Counter(old)).most_common(3)}")
    for phase, values in reference["phases"].items():
        for key in ("tick", "checks", "held"):
            if current["phases"][phase][key] != values[key]:
                raise ValueError(f"different {phase} {key}")


def load_config(path, *, restoring=False):
    data = json.loads(path.read_text(encoding="utf8"))
    paths = {}
    for key in ("snapshot", "seeds", "eula", "home", "resources", "a", "b"):
        if restoring and key in ("snapshot", "seeds"):
            continue
        target = (path.parent / data[key]).resolve(strict=True)
        if not (target.is_dir() if key in ("resources", "home") else target.is_file()):
            raise ValueError(f"invalid {key}: {target}")
        paths[key] = target
    return SimpleNamespace(**paths)


def run(config, out, order, windows, report):
    seeds = saves.read_seeds(config.seeds)
    if ("minecraft:overworld", 8, -22) not in seeds:
        raise ValueError("Alpha fan rig chunk (8, -22) must be seeded")
    reference = None
    for index, label in enumerate(order):
        name = f"{index+1}-{label}"
        game = getattr(config, label)
        print(f"{name}: {game}", flush=True)
        with TemporaryDirectory(dir=out, prefix="lab-") as tmp:
            dest = Path(tmp) / "instance"
            with (out / f"{name}.log").open("w", encoding="utf8", buffering=1) as log:
                native = report["backend"] == "native"
                with server(config, game, dest, log, native=native) as world:
                    phases = fan_wash.run(world, windows)
                    if native:
                        before_save = fan_wash.inspect_live(world)
            items = read_items(dest)
            state = saves.state(dest, seeds)
            row = dict(label=label, game=str(game), phases=phases, items=items,
                       machines=len(state[0]), belt_chunks=len(state[1]))
            report["runs"].append(row)
            if native:
                row["live_matches_save"] = items == before_save
                if items != before_save:
                    row["live_items"] = before_save
                    raise ValueError("live and saved items differ")
            row["output"] = fan_wash.verify(items)
            if reference is None:
                reference = state
            else:
                changes = saves.compare(reference, state)
                if changes:
                    raise ValueError(f"{len(changes)} machine/belt changes: {changes[:5]}")
                compare(report["runs"][0], row)
            print(name, row["output"], flush=True)
    for phase in report["runs"][0]["phases"]:
        values = {label: median(ms for r in report["runs"] if r["label"] == label
                                for ms in r["phases"][phase]["mspt"]) for label in "ab"}
        a, b = values["a"], values["b"]
        report["median_mspt"][phase] = values
        print(f"{phase}: {a:.3f} -> {b:.3f} ms/tick")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path)
    parser.add_argument("--legacy-console", action="store_true", help="pre-test-lab builds only")
    parser.add_argument("out", type=Path, help="new directory only")
    parser.add_argument("--quick", action="store_true", help="one AB pair, one window per phase")
    args = parser.parse_args()
    config = load_config(args.config)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    report = dict(scenario="fan_wash", passed=False, runs=[], median_mspt={},
                  backend="console" if args.legacy_console else "native")
    try:
        run(config, out, "ab" if args.quick else "abba", 1 if args.quick else 4, report)
        report["passed"] = True
    except Exception as exc:
        report["error"] = str(exc)
        raise
    finally:
        (out / "report.json").write_text(json.dumps(report, indent=2), encoding="utf8")


if __name__ == "__main__":
    benchlock.run_locked(main, "test-lab")
