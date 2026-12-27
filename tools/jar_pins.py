"""The game jars a native mod manifest pins: every `[[jar]]`, not only the first (Create).

An addon (Ore Excavation and the like) adds its own `[[jar]]` next to Create's; tools that stage, check
or ship jars must carry all of them.
"""
import re
import tomllib
from pathlib import Path

SHA512 = re.compile(r"[0-9a-f]{128}")
ID = re.compile(r"[a-z0-9_.-]+")


def pins(manifest: Path) -> list[dict]:
    """Every `[[jar]]` of `manifest`, in file order. Refuses a missing or malformed id or sha512 and a
    repeated id, so a caller never ships or copies a jar it cannot name."""
    jars = tomllib.loads(manifest.read_text(encoding="utf-8")).get("jar", [])
    if not jars:
        raise ValueError(f"{manifest}: no [[jar]]")
    seen = set()
    for jar in jars:
        if not ID.fullmatch(str(jar.get("id", ""))):
            raise ValueError(f"{manifest}: bad jar id {jar.get('id')!r}")
        if not SHA512.fullmatch(str(jar.get("sha512", ""))):
            raise ValueError(f"{manifest}: bad sha512 for jar {jar['id']}")
        if jar["id"] in seen:
            raise ValueError(f"{manifest}: jar {jar['id']} pinned twice")
        seen.add(jar["id"])
    return jars


def create_pin(jars: list[dict]) -> dict:
    """The Create jar among `jars` (id `create`)."""
    for jar in jars:
        if jar["id"] == "create":
            return jar
    raise ValueError("no jar with id create")
