#!/usr/bin/env python3
"""One-time setup of a fresh kubache checkout.

crates/create-builtin compiles mods/create-sunrise/create from its own manifest folder, and some of
create-sunrise's tests find their files through CARGO_MANIFEST_DIR (data/, src/, assets/). Link
those folders into crates/create-builtin (directory junctions on Windows, symlinks elsewhere).
"""
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WRAPPER = ROOT / "crates" / "create-builtin"
MOD = ROOT / "mods" / "create-sunrise" / "create"


def main():
    for name in ("data", "src", "assets"):
        link, target = WRAPPER / name, MOD / name
        if link.exists():
            print(f"ok      {link}")
            continue
        if sys.platform == "win32":
            subprocess.run(["cmd", "/c", "mklink", "/J", str(link), str(target)], check=True,
                           stdout=subprocess.DEVNULL)
        else:
            os.symlink(target, link, target_is_directory=True)
        print(f"linked  {link} -> {target}")


if __name__ == "__main__":
    main()
