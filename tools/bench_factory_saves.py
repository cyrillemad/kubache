#!/usr/bin/env python3
"""Compare local bench_factory_live saves from identical seeded scenarios.

Trusted Kubache region files only. Keep exact tag types, float bits, strings
and list order. Compound order, region timestamps and compression may differ.
"""
import argparse
import io
import json
from pathlib import Path
import struct
import zlib


def nbt(raw):
    stream = io.BytesIO(raw)

    def read(size):
        data = stream.read(size)
        if len(data) != size:
            raise ValueError("truncated NBT")
        return data

    def count():
        n = struct.unpack(">i", read(4))[0]
        if not 0 <= n <= len(raw):
            raise ValueError("invalid NBT length")
        return n

    def string():
        return read(int.from_bytes(read(2), "big"))

    def value(kind):
        if 1 <= kind <= 6:
            return read((1, 2, 4, 8, 4, 8)[kind - 1])
        if kind in (7, 11, 12):
            return read(count() * {7: 1, 11: 4, 12: 8}[kind])
        if kind == 8:
            return string()
        if kind == 9:
            child = read(1)[0]
            return child, [value(child) for _ in range(count())]
        if kind == 10:
            fields = {}
            while child := read(1)[0]:
                key = string()
                if key in fields:
                    raise ValueError(f"duplicate tag {key!r}")
                fields[key] = (child, value(child))
            return fields
        raise ValueError(f"unknown tag type {kind}")

    if read(3) != b"\x0a\x00\x00":
        raise ValueError("expected unnamed root compound")
    root = value(10)
    if stream.read(1):
        raise ValueError("trailing NBT data")
    return root


def region_record(root, x, z):
    path = root / f"r.{x // 32}.{z // 32}.mca"
    with path.open("rb") as f:
        f.seek(4 * (x % 32 + 32 * (z % 32)))
        offset = int.from_bytes(f.read(3), "big") * 4096
        if offset < 8192:
            raise ValueError(f"missing seeded chunk {x}, {z}")
        f.seek(offset)
        size, codec = struct.unpack(">IB", f.read(5))
        if codec != 2 or size < 2:
            raise ValueError("expected local zlib chunk")
        return nbt(zlib.decompress(f.read(size - 1)))


def chunk(root, x, z):
    result = region_record(root, x, z)
    if (result[b"xPos"], result[b"zPos"]) != ((3, struct.pack(">i", x)), (3, struct.pack(">i", z))):
        raise ValueError("region slot mismatch")
    return result


def state(run, seeds):
    entities, belts = {}, {}
    for dim, x, z in seeds:
        folder = run / "world/dimensions" / Path(*dim.split(":")) / "region"
        data = chunk(folder, x, z)
        for e in data[b"block_entities"][1][1]:
            if not e[b"id"][1].startswith((b"create:", b"createdieselgenerators:")):
                continue
            pos = (dim, *(struct.unpack(">i", e[k][1])[0] for k in (b"x", b"y", b"z")))
            if pos in entities:
                raise ValueError(f"duplicate block entity {pos}")
            entities[pos] = e
        attachments = data.get(b"sunrise:attachments", (10, {}))[1]
        create = attachments.get(b"create", (10, {}))[1]
        if b"belts" in create:
            belts[dim, x, z] = create[b"belts"]
    if not entities:
        raise ValueError("no Create entities in sample")
    return entities, belts


def compare(before, after):
    diff = []
    for label, a, b in zip(("entities", "belts"), before, after):
        for pos in sorted(a.keys() | b.keys()):
            if a.get(pos) != b.get(pos):
                keys = []
                if label == "entities" and pos in a and pos in b:
                    keys = sorted(k.decode(errors="replace") for k in a[pos].keys() | b[pos].keys()
                                  if a[pos].get(k) != b[pos].get(k))
                diff.append((label, pos, keys))
    return diff


def read_seeds(path):
    seeds = set()
    for line in path.read_text(encoding="utf8").splitlines():
        if line.strip() and not line.startswith("#"):
            dim, x, z = line.split()
            if not all(p.isidentifier() for p in dim.split(":")) or dim.count(":") != 1:
                raise ValueError(f"unsupported dimension {dim}")
            seeds.add((dim, int(x), int(z)))
    return seeds


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--seeds", required=True, type=Path)
    args = parser.parse_args()
    seeds = read_seeds(args.seeds)
    runs = sorted(p.parent for p in args.output.glob("*/result.json"))
    if len(runs) < 2:
        parser.error("need two completed runs of the same scenario")
    baseline = state(runs[0], seeds)
    print(f"{len(seeds)} chunks, {len(baseline[0])} entities, {len(baseline[1])} belt columns")
    for run in runs[1:]:
        diff = compare(baseline, state(run, seeds))
        print(f"{runs[0].name} vs {run.name}: {len(diff)} differences")
        if diff:
            raise SystemExit(json.dumps(diff[:10]))


if __name__ == "__main__":
    main()
