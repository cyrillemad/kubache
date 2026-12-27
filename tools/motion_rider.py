"""Measure F5 body displacement along the MotionYard straight, on both clients."""
import argparse
import json
import math
from collections import defaultdict
from pathlib import Path


def frames(path):
    # Match the camera and both submitted player meshes by animation time.
    # A freeze can submit a frame more than once at the same animation time.
    samples = {}
    toggles = []
    mode = "initial"
    with path.open(encoding="utf8", errors="replace") as source:
        for line in source:
            if line.startswith("YARDFILTER "):
                mode = "on" if int(line.split()[1]) else "off"
                toggles.append(mode)
            elif line.startswith(("YARDPOSE ", "YARDBODY ")):
                label, *values = line.split()
                row = list(map(float, values))
                if label == "YARDPOSE":
                    samples.setdefault(row[1], {})["camera"] = row
                else:
                    who = "own" if row[3] else "peer"
                    samples.setdefault(row[1], {})[who] = (mode, row)
    return samples, toggles


def measure(path):
    samples, toggles = frames(path)
    by_view = defaultdict(list)
    previous = None
    gaps = defaultdict(int)
    for sample in samples.values():
        camera = sample.get("camera")
        if camera is None:
            continue
        old, previous = previous, camera
        if old is None or not (0 < camera[0] - old[0] < 0.125):
            continue
        if not (19 < camera[3] < 126 and camera[5] < 3):
            continue
        dx = camera[3] - old[3]
        if abs(dx) < 1e-5:
            continue
        leg = "out" if dx > 0 else "back"
        for who in ("own", "peer"):
            if who not in sample:
                gaps[leg + "_" + who] += 1
                continue
            mode, body = sample[who]
            if not math.isfinite(body[7]):
                gaps[leg + "_" + who] += 1
                continue
            # YARDBODY min/max are the actual camera-relative vertex bounds.
            mid = (body[13] + body[16]) * 0.5 + camera[6]
            by_view[leg, who, mode].append((mid - body[7], body[7] - camera[3]))
    rows = []
    for (leg, who, mode), points in sorted(by_view.items()):
        body, feet = zip(*points)
        rows.append(dict(leg=leg, model=who, mode=mode, frames=len(body),
                         body_x_range=max(body) - min(body),
                         feet_x_range=max(feet) - min(feet)))
    if {r["leg"] for r in rows if r["model"] == "own" and r["frames"] >= 20} != {"out", "back"}:
        raise ValueError(f"Incomplete round trip or no F5 body trace in {path}")
    return dict(rows=rows, toggles=toggles, missing_model=dict(gaps))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    folder = parser.parse_args().directory
    results = {role: measure(folder / role / "ctl.log") for role in ("host", "guest")}
    print(json.dumps(results, indent=2))
