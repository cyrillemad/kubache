"""Cold snapshots of trusted local Test Lab instances, after clean shutdown only."""
import gzip
import hashlib
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory

from bench_factory_saves import nbt


ROOTS = ("world", "sunrise-mod-data")
FORMAT = "kubache-lab/1"


def saved_tick(root):
    with gzip.open(root / "world/level.dat", "rb") as stream:
        kind, raw = nbt(stream.read())[b"Data"][1][b"Time"]
    if kind != 4:
        raise ValueError("invalid world time")
    return int.from_bytes(raw, "big", signed=True)


def linked(file):
    return file.is_symlink() or getattr(file, "is_junction", lambda: False)()


def copy_state(source, dest):
    hashes = {}
    for folder in ROOTS:
        root = source / folder
        if linked(root) or not root.is_dir():
            raise ValueError(f"invalid snapshot directory: {root}")
        (dest / folder).mkdir()
        for file in root.rglob("*"):
            key = file.relative_to(source)
            if linked(file):
                raise ValueError(f"linked snapshot path: {key}")
            if key == Path("world/session.lock"):
                continue
            if file.is_dir():
                (dest / key).mkdir(parents=True, exist_ok=True)
                continue
            if not file.is_file():
                raise ValueError(f"unexpected snapshot entry: {key}")
            target = dest / key
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(file, target)
            with target.open("rb") as stream:
                hashes[key.as_posix()] = hashlib.file_digest(stream, "sha256").hexdigest()
    return hashes


def capture(instance, checkpoint, tick):
    if checkpoint.exists() or checkpoint.resolve().is_relative_to(instance.resolve()):
        raise ValueError("checkpoint requires a new path outside the instance")
    if saved_tick(instance) != tick:
        raise ValueError("saved tick differs from live tick")
    checkpoint.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=checkpoint.parent, prefix="capture-") as tmp:
        ready = Path(tmp) / "snapshot"
        ready.mkdir()
        manifest = dict(format=FORMAT, tick=tick, files=copy_state(instance, ready))
        (ready / "manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf8")
        ready.rename(checkpoint)


def restore(checkpoint, dest):
    if dest.resolve().is_relative_to(checkpoint.resolve()):
        raise ValueError("restore requires a separate instance")
    manifest = json.loads((checkpoint / "manifest.json").read_text(encoding="utf8"))
    if manifest["format"] != FORMAT:
        raise ValueError("unsupported snapshot format")
    dest.mkdir()
    if copy_state(checkpoint, dest) != manifest["files"]:
        raise ValueError("snapshot file checksum mismatch")
    if saved_tick(dest) != manifest["tick"]:
        raise ValueError("snapshot tick mismatch")
    return manifest["tick"]
