#!/usr/bin/env python3
"""Geometry statistics of Create's block models, read from the Create jar.

For each model: cuboid elements, quads (faces with a texture), and quads that are fully hidden
inside or against another element (never visible from any angle), i.e. what a mesh optimizer
could drop before the model is ever drawn.

    python tools/model_stats.py                       # the kinetic partials
    python tools/model_stats.py create:block/gearbox  # any models
"""
import argparse
import json
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
JARS = ROOT / ".local" / "home" / "jars"
DEFAULT = [
    "create:block/shaft",
    "create:block/cogwheel_shaftless",
    "create:block/cogwheel_shaft",
    "create:block/large_cogwheel_shaftless",
    "create:block/gearbox",
]
# Face normal axis and side for each face name.
FACES = {"down": (1, 0), "up": (1, 1), "north": (2, 0), "south": (2, 1), "west": (0, 0), "east": (0, 1)}
EPS = 1e-4


def model_path(name):
    ns, _, path = name.partition(":") if ":" in name else ("minecraft", ":", name)
    return f"assets/{ns}/models/{path}.json"


def load(jar, name, seen=None):
    """The model's elements after resolving `parent` (None for vanilla parents not in the jar)."""
    seen = seen or set()
    if name in seen:
        return None
    seen.add(name)
    try:
        data = json.loads(jar.read(model_path(name)))
    except KeyError:
        return None
    if "elements" in data:
        return data["elements"]
    return load(jar, data["parent"], seen) if "parent" in data else None


def face_rect(el, face):
    """(axis, plane coordinate, ((u0, u1), (v0, v1))) of an element face, in model units."""
    a, side = FACES[face]
    lo, hi = el["from"], el["to"]
    plane = hi[a] if side else lo[a]
    others = [i for i in range(3) if i != a]
    return a, side, plane, tuple((min(lo[i], hi[i]), max(lo[i], hi[i])) for i in others)


def hidden(el, face, elements):
    """A face is hidden when another unrotated element covers its whole rectangle, from inside or
    pressed flat against it."""
    if "rotation" in el and el["rotation"].get("angle", 0):
        return False
    a, side, plane, rect = face_rect(el, face)
    others = [i for i in range(3) if i != a]
    for other in elements:
        if other is el or ("rotation" in other and other["rotation"].get("angle", 0)):
            continue
        lo = [min(other["from"][i], other["to"][i]) for i in range(3)]
        hi = [max(other["from"][i], other["to"][i]) for i in range(3)]
        # The plane must lie within the other box (inclusive of its faces), excluding the case
        # where the other box only touches it from the face's outward side... which also hides it.
        if not (lo[a] - EPS <= plane <= hi[a] + EPS):
            continue
        # Touching from the inner side only (other box behind the face) does not cover it.
        outward = 1 if side else -1
        if abs(plane - (hi[a] if outward < 0 else lo[a])) > EPS and not (lo[a] + EPS < plane < hi[a] - EPS):
            continue
        if all(lo[i] - EPS <= rect[k][0] and rect[k][1] <= hi[i] + EPS for k, i in enumerate(others)):
            return True
    return False


def stats(elements):
    quads = hid = 0
    for el in elements:
        for face, spec in el.get("faces", {}).items():
            if "uv" not in spec and "texture" not in spec:
                continue
            quads += 1
            if hidden(el, face, elements):
                hid += 1
    return len(elements), quads, hid


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("models", nargs="*", default=DEFAULT)
    ap.add_argument("--jar", type=Path, default=next(JARS.glob("*.jar"), None))
    args = ap.parse_args()
    if not args.jar:
        raise SystemExit(f"no Create jar in {JARS}")
    with zipfile.ZipFile(args.jar) as jar:
        print(f"| model | elements | quads | vertices | hidden quads | after culling |")
        print(f"|---|---|---|---|---|---|")
        for name in args.models:
            els = load(jar, name)
            if els is None:
                print(f"| {name} | (not found) | | | | |")
                continue
            n, q, h = stats(els)
            print(f"| {name} | {n} | {q} | {q * 4} | {h} ({100 * h / max(q, 1):.0f}%) | {q - h} |")


if __name__ == "__main__":
    main()
