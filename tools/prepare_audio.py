#!/usr/bin/env python3
"""Restore local client sounds after preparing Kubache resources.

Run python tools/prepare_audio.py with the pinned Minecraft version installed.
The game keeps the data file open for its lifetime. Restart it after repair.
"""
import argparse
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CORE = ROOT / "core"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--resources", type=Path, default=ROOT / ".local" / "resources",
                        help="prepared client folder (default: .local/resources)")
    parser.add_argument("--minecraft-dir", type=Path, help="override launcher folder discovery")
    args = parser.parse_args()
    resources = args.resources.resolve()
    if not (resources / "sunrise-resources.json").is_file():
        parser.error(f"prepare client resources first: {resources}")

    prepare = ["cargo", "run", "--quiet", "--locked", "--manifest-path", CORE / "Cargo.toml",
               "-p", "sunrise-prepare", "--"]
    target = ["--root", CORE, "--output", resources]
    source = ["--minecraft-dir", args.minecraft_dir.resolve()] if args.minecraft_dir else []
    # 'sounds' verifies the full set and invalidates the old cache even if
    # the loose files are already correct. 'extras' would skip that case.
    for command in (["sounds", *target, *source], ["data-file", *target]):
        result = subprocess.run([*prepare, *command], cwd=ROOT)
        if result.returncode:
            return result.returncode
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
