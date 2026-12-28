"""Verify the staged base package without starting Minecraft or reading user data."""
import argparse
import tomllib
from pathlib import Path


def check(directory):
    package = directory / "sunrise-native-mods/create"
    manifest = tomllib.loads((package / "sunrise-mod.toml").read_text(encoding="utf-8"))
    if [pin["id"] for pin in manifest["jar"]] != ["create"] or manifest.get("namespaces"):
        raise SystemExit("Expected only the Create pin and namespace")
    forbidden = ("createdieselgenerators", "createoreexcavation")
    for section in ("assets", "data"):
        for name in forbidden:
            if (package / section / name).exists():
                raise SystemExit(f"Unexpected extension folder {section}/{name}")
    for path in (package / "data").rglob("*.json"):
        content = path.read_bytes()
        if any((name + ":").encode() in content for name in forbidden):
            raise SystemExit(f"Unresolved add-on reference in {path.relative_to(package)}")
    recipes = Path(__file__).resolve().parents[1] / "mods/create-sunrise/create/data/create/recipe"
    for path in recipes.rglob("*.json"):
        if (package / "data/create/recipe" / path.relative_to(recipes)).read_bytes() != path.read_bytes():
            raise SystemExit(f"Recipe mismatch in {path.name}")
    print("Create-only package OK")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    check(parser.parse_args().directory)
