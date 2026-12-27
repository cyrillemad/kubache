#!/usr/bin/env python3
"""Compare two folders of same-named screenshots pixel by pixel (front "icons").

    python tools/compare_shots.py .local/icons-shots/before .local/icons-shots/after [--out DIR]

For each PNG in both: how many pixels differ, the largest channel difference, and a diff image
(differing pixels in magenta over a darkened copy of the first) written to --out.
Optionally --box x0,y0,x1,y1 (window pixels) restricts the count to the inventory panel.
"""
import argparse
from pathlib import Path

from PIL import Image, ImageChops


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("a", type=Path)
    ap.add_argument("b", type=Path)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--box", help="x0,y0,x1,y1 to count in")
    args = ap.parse_args()
    box = tuple(int(v) for v in args.box.split(",")) if args.box else None
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
    for pa in sorted(args.a.glob("*.png")):
        pb = args.b / pa.name
        if not pb.exists():
            continue
        a = Image.open(pa).convert("RGB")
        b = Image.open(pb).convert("RGB")
        if a.size != b.size:
            print(f"{pa.name}: sizes differ {a.size} {b.size}")
            continue
        if box:
            a, b = a.crop(box), b.crop(box)
        diff = ImageChops.difference(a, b)
        flat = getattr(diff, "get_flattened_data", diff.getdata)
        px = list(flat())
        changed = [max(p) for p in px if max(p) > 0]
        big = [d for d in changed if d > 8]
        print(f"{pa.name:22} differing {len(changed):6} of {len(px)} px, >8: {len(big):5}, "
              f"max {max(changed, default=0)}")
        if args.out:
            mask = diff.convert("L").point(lambda v: 255 if v > 0 else 0)
            dark = a.point(lambda v: v // 3)
            dark.paste((255, 0, 255), mask=mask)
            dark.save(args.out / pa.name)


if __name__ == "__main__":
    main()
