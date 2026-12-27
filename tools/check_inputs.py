"""Verify the expected local game inputs without fetching or copying anything."""
import hashlib
from pathlib import Path
from jar_pins import pins

root = Path(__file__).resolve().parents[1]
local = root / ".local"
bad = False
if not (local / "resources/sunrise-resources.json").is_file():
    print("Missing prepared resources. See core/README.md.")
    bad = True
for jar in pins(root / "game/create-builtin.toml"):
    path = local / "home/jars" / (jar["sha512"] + ".jar")
    status = "missing"
    if path.is_file():
        with path.open("rb") as stream:
            status = "OK" if hashlib.file_digest(stream, "sha512").hexdigest() == jar["sha512"] else "wrong hash"
    print(jar["id"], jar["version"], status)
    bad |= status != "OK"
raise SystemExit(int(bad))
