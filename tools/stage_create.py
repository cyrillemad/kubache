"""Install the tracked native Create package beside a local development binary."""
import argparse
import shutil
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MOD = ROOT / "mods/create-sunrise/create"
MANIFEST = ROOT / "game/create-builtin.toml"

def base_files(folder, names):
    relative = Path(folder).relative_to(MOD).as_posix()
    if relative in ("assets", "data"):
        return {"createdieselgenerators", "createoreexcavation"}
    if relative == "data/c/tags/fluid":
        return {"crude_oil.json", "diesel.json", "gasoline.json", "plantoil.json", "fuel.json"}
    if relative == "data/minecraft/tags/block":
        return {"needs_iron_tool.json"}
    if relative == "data/minecraft/tags/block/mineable":
        return {"pickaxe.json"}
    return set()


def stage(exe_dir):
    base = exe_dir.resolve() / "sunrise-native-mods"
    base.mkdir(parents=True, exist_ok=True)
    target = base / "create"
    if target.is_symlink() or (target.exists() and
            not (target / ".kubache-staged").is_file()):
        raise SystemExit("Choose an empty output or a previously staged Kubache directory")
    with tempfile.TemporaryDirectory(dir=base) as tmp:
        new = Path(tmp) / "new"
        for sub in ("assets", "data"):
            shutil.copytree(MOD / sub, new / sub, ignore=base_files)
        shutil.copyfile(MANIFEST, new / "sunrise-mod.toml")
        (new / ".kubache-staged").touch()
        old = Path(tmp) / "old"
        if target.exists():
            target.rename(old)
        try:
            new.rename(target)
        except OSError:
            if old.exists():
                old.rename(target)
            raise
    print(f"Staged {target}")

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe-dir", type=Path, default=ROOT / "core/target/fast")
    stage(parser.parse_args().exe_dir)
