"""Build a conservative Create startup list from a local Sunrise world backup."""
import argparse
import re
import zipfile
import zlib
from pathlib import Path

REGION = re.compile(r"(?:[^/]+/)?dimensions/([a-z0-9_.-]+)/([a-z0-9_./-]+)/region/r\.(-?\d+)\.(-?\d+)\.mca")
# Match namespaced identifiers, not just machine entities. Belts, shafts and pipes
# need tickets too. Ignore metadata, ores, road surfaces and plain track.
# The live Create index rejects stale hits.
CANDIDATE = re.compile(rb"(?:create|createdieselgenerators|createoreexcavation):(?![a-z_]*zinc_ore)[a-z0-9_]+")


SKIP = {
    b"create:track", b"create:fake_track", b"create:fields", b"create:kinetic",
    b"createdieselgenerators:asphalt_block", b"createoreexcavation:ore_vein_type",
}


def scan(archive):
    seen = 0
    hits = set()
    for path in archive.namelist():
        match = REGION.fullmatch(path)
        if not match:
            continue
        namespace, name, rx, rz = match.groups()
        data = archive.read(path)
        if len(data) < 8192:
            raise ValueError(f"{path}: truncated header")
        for slot in range(1024):
            offset = int.from_bytes(data[slot * 4:slot * 4 + 3], "big") * 4096
            if not offset:
                continue
            seen += 1
            size = int.from_bytes(data[offset:offset + 4], "big")
            if offset < 8192 or size < 2 or offset + 4 + size > len(data):
                raise ValueError(f"{path}: bad record {slot}")
            codec = data[offset + 4]
            payload = data[offset + 5:offset + 4 + size]
            if codec in (1, 2):
                payload = zlib.decompress(payload, 47)
            elif codec != 3:
                raise ValueError(f"{path}: unsupported compression {codec}")
            if any(m.group() not in SKIP for m in CANDIDATE.finditer(payload)):
                hits.add((f"{namespace}:{name}", int(rx) * 32 + slot % 32, int(rz) * 32 + slot // 32))
    if not seen:
        raise ValueError("No Sunrise region records in archive")
    return seen, sorted(hits)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("backup", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    with zipfile.ZipFile(args.backup) as archive:
        seen, hits = scan(archive)
    text = "".join(f"{dim} {x} {z}\n" for dim, x, z in hits)
    if len(text) > 4 * 1024 * 1024:
        raise ValueError("Startup list exceeds the server's 4 MiB reader")
    with args.output.open("x", encoding="ascii", newline="\n") as out:
        out.write(text)
    print(f"{seen} records, {len(hits)} candidates")


if __name__ == "__main__":
    main()
