#!/usr/bin/env python3
"""One line per run of a bench_gears.py output (its stdout, or a result folder's JSON files)."""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from bench_gears import summarize  # noqa: E402


def rows(src):
    p = Path(src)
    if p.is_dir():
        for f in sorted(p.glob("*.json")):
            yield f.stem, summarize(json.loads(f.read_text()))
        return
    for line in p.read_text().splitlines():
        try:
            name, body = line.split(" ", 1)
            yield name, json.loads(body)
        except ValueError:
            continue


for src in sys.argv[1:]:
    print(src)
    for name, d in rows(src):
        g = lambda k: d.get(k, float("nan"))
        print(f"  {name:14} fps {g('avg_fps'):6.1f}  cpu {g('cpu.avg_ms'):6.1f}  prepare {g('phases_avg_ms.prepare'):6.1f}"
              f"  render {g('phases_avg_ms.render'):5.1f}  tick {g('phases_avg_ms.tick'):5.1f}  gpu {g('gpu.avg_ms'):5.1f}")
