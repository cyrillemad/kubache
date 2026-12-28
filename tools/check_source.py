"""Offline checks for a source checkout. No credentials or game files needed."""
from pathlib import Path
import subprocess
import tomllib
from jar_pins import pins

root = Path(__file__).resolve().parents[1]
files = set(subprocess.check_output(["git","ls-files","-z"],cwd=root).decode().split("\0"))
for name in files:
    if name.startswith("core/crates/sunrise-mod-package/tests/") and name.endswith(".smod"):
        continue  # Sunrise parser fixtures, including intentional malformed archives.
    if name.endswith((".jar",".smod",".sqlite",".pfx",".pem",".key",".env")) or Path(name).name in {"gate.toml","publish.toml",".gitmodules"}:
        raise SystemExit(f"Unexpected tracked file {name}")
for name in ("core/LICENSE","core/THIRD_PARTY_NOTICES.md","mods/create-sunrise/create/NOTICE.md",
             "mods/create-sunrise/create/src/lib.rs","game/src/main.rs"):
    if name not in files:
        raise SystemExit(f"Missing {name}")
settings = tomllib.loads((root / "distribution/launcher/baked.toml").read_text())
if any(settings.values()):
    raise SystemExit("Operator configuration present in source build")
manifest = root / "game/create-builtin.toml"
if [j["id"] for j in pins(manifest)] != ["create"]:
    raise SystemExit("Unexpected dependencies in the base profile")
for folder in (".","core","distribution","mods/create-sunrise/create"):
    subprocess.run(["cargo","metadata","--no-deps","--locked","--offline","--format-version","1"],
                   cwd=root / folder, stdout=subprocess.DEVNULL, check=True)
if tomllib.loads(manifest.read_text(encoding="utf-8")).get("namespaces"):
    raise SystemExit("Unexpected add-on namespaces in the base profile")
print("Source layout, manifests and external pins OK")
