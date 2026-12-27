#!/usr/bin/env python3
"""Package the Kubache launcher for the released platforms (windows-x64 and macos-arm64).

    python distribution/package.py                       # both released platforms, release check
    python distribution/package.py --platform windows-x64
    python distribution/package.py --dev                 # skip the baked.toml check (local tests only)

Output lands in distribution/dist/<platform>/: kubache-launcher.exe for windows-x64,
Kubache.zip (Kubache.app with the launcher, Info.plist and icon) for macos-arm64, and
VERSION (the crate version the binary reports with --version; `kubache-publish launcher` reads it).
macOS is cross-built from Windows with cargo-zigbuild and zig from <repo>/.local/fp-cross
(same recipe as tools/build_alpha.py). linux-x64 is known but not released yet.
"""
import argparse
import base64
import binascii
import os
import re
import shutil
import struct
import subprocess
import sys
import time
import tomllib
import zipfile
from pathlib import Path

PLATFORMS = ("windows-x64", "linux-x64", "macos-arm64")
# Mirrors Platform::RELEASED in dist-format and RELEASE_PLATFORMS in tools/build_alpha.py (CLAUDE.md).
RELEASE_PLATFORMS = ("windows-x64", "macos-arm64")
SCRIPT_ROOT = Path(__file__).resolve().parents[1]
DIST = SCRIPT_ROOT / "distribution"
BAKED = DIST / "launcher" / "baked.toml"
PLIST = DIST / "launcher" / "macos" / "Info.plist"
MAC_TARGET = "aarch64-apple-darwin"

LC_CODE_SIGNATURE = 0x1D
MH_MAGIC_64 = 0xFEEDFACF
CPU_TYPE_ARM64 = 0x0100000C


def launcher_version() -> str:
    with open(DIST / "Cargo.toml", "rb") as f:
        return tomllib.load(f)["workspace"]["package"]["version"]


def find_local_root() -> Path:
    """Directory holding .local/: this worktree, else the main checkout (worktrees share it)."""
    if (SCRIPT_ROOT / ".local").is_dir():
        return SCRIPT_ROOT
    r = subprocess.run(["git", "rev-parse", "--git-common-dir"], cwd=SCRIPT_ROOT, capture_output=True, text=True)
    if r.returncode == 0:
        main = (SCRIPT_ROOT / r.stdout.strip()).resolve().parent
        if (main / ".local").is_dir():
            return main
    return SCRIPT_ROOT


def target_dir() -> Path:
    return SCRIPT_ROOT / "core" / "target"  # root .cargo/config.toml


# ---- --release-check -------------------------------------------------------

def release_problems(baked: dict) -> list[str]:
    problems = []
    url = baked.get("gates_url", "")
    if not isinstance(url, str) or not url.startswith("https://") or len(url) <= len("https://"):
        problems.append(f"gates_url must be an https:// URL (is {url!r})")
    keys = baked.get("owner_keys", [])
    if not keys:
        problems.append("owner_keys is empty: put the owner's public key in (kubache-publish keygen)")
    for i, k in enumerate(keys):
        kid, key = k.get("id", ""), k.get("key", "")
        try:
            raw = base64.b64decode(key, validate=True)
        except (binascii.Error, ValueError, TypeError):
            raw = b""
        if not kid or len(raw) != 32 or not any(raw):
            problems.append(f"owner_keys[{i}]: needs a non-empty id and a base64 32-byte ed25519 public key")
    gates = baked.get("gates", [])
    if not gates:
        problems.append("gates is empty: put at least one gate in (api, game, cert_sha256)")
    for i, g in enumerate(gates):
        for field in ("api", "game"):
            v = g.get(field, "")
            if not v or ":" not in v:
                problems.append(f"gates[{i}].{field}: needs host:port (is {v!r})")
        pin = str(g.get("cert_sha256", ""))
        if not re.fullmatch(r"[0-9a-fA-F]{64}", pin) or int(pin, 16) == 0:
            problems.append(f"gates[{i}].cert_sha256: must be 64 hex chars from `kubache-gate cert-fingerprint`, not a placeholder")
    return problems


def release_check() -> list[str]:
    try:
        with open(BAKED, "rb") as f:
            baked = tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError) as e:
        return [f"cannot read {BAKED}: {e}"]
    return release_problems(baked)


# ---- Mach-O ----------------------------------------------------------------

def check_macho_arm64_signed(data: bytes) -> None:
    """Raise ValueError unless data is a 64-bit arm64 Mach-O with an LC_CODE_SIGNATURE command."""
    if len(data) < 32:
        raise ValueError("file too short for a Mach-O header")
    magic, cputype, _sub, _ftype, ncmds, sizeofcmds = struct.unpack_from("<IiiIII", data, 0)
    if magic != MH_MAGIC_64:
        raise ValueError(f"not a little-endian 64-bit Mach-O (magic {magic:#x})")
    if cputype != CPU_TYPE_ARM64:
        raise ValueError(f"not arm64 (cputype {cputype:#x})")
    off, end = 32, 32 + sizeofcmds
    for _ in range(ncmds):
        if off + 8 > end:
            break
        cmd, size = struct.unpack_from("<II", data, off)
        if cmd == LC_CODE_SIGNATURE:
            return
        if size < 8:
            break
        off += size
    raise ValueError("no LC_CODE_SIGNATURE: Apple Silicon will refuse to run this binary")


# ---- builds ----------------------------------------------------------------

def run(argv, env_extra=None) -> None:
    env = {**os.environ, **(env_extra or {})}
    r = subprocess.run(argv, cwd=SCRIPT_ROOT, env=env)
    if r.returncode != 0:
        raise RuntimeError(f"`{' '.join(argv)}` failed ({r.returncode})")


def smoke_windows(exe: Path) -> None:
    """Start the launcher for ~3 s and kill it; remove launcher.lock only if this run created it."""
    local = os.environ.get("LOCALAPPDATA")
    lock = Path(local) / "Kubache" / "launcher.lock" if local else None
    existed = lock is not None and lock.exists()
    p = subprocess.Popen([str(exe)])
    try:
        time.sleep(3)
        if p.poll() is not None:
            raise RuntimeError(f"{exe.name} exited within 3 s (code {p.returncode})")
    finally:
        if p.poll() is None:
            p.kill()
        p.wait()
    if lock is not None and not existed and lock.exists():
        lock.unlink()
    print("smoke: launcher stayed up for 3 s")


def check_reported_version(exe: Path) -> None:
    """The binary must report exactly the crate version: self-update compares the two."""
    r = subprocess.run([str(exe), "--version"], capture_output=True, text=True, timeout=30)
    got, want = r.stdout.strip(), launcher_version()
    if r.returncode != 0 or got != want:
        raise RuntimeError(f"{exe.name} --version says {got!r} (exit {r.returncode}), expected {want!r}")


def build_windows(out: Path, smoke: bool) -> Path:
    run(["cargo", "build", "--release", "-p", "kubache-launcher", "--manifest-path", str(DIST / "Cargo.toml")])
    src = target_dir() / "release" / "kubache-launcher.exe"
    if not src.is_file():
        raise RuntimeError(f"binary missing: {src}")
    dst = out / "kubache-launcher.exe"
    shutil.copyfile(src, dst)
    if os.name == "nt":
        check_reported_version(dst)
        if smoke:
            smoke_windows(dst)
    return dst


def build_macos(out: Path) -> Path:
    local = find_local_root() / ".local"
    cross = [str(local / "fp-cross" / "bin"), str(local / "fp-cross" / "ziglang")]
    sdk = local / "apple" / "MacOSX15.5.sdk"
    for p in (*map(Path, cross), sdk):
        if not p.is_dir():
            raise RuntimeError(f"missing {p} (cross-build toolchain)")
    env = {"PATH": os.pathsep.join(cross + [os.environ.get("PATH", "")]), "SDKROOT": str(sdk)}
    # KUBACHE_ZIG_PLIST is only for the game's embedded plist (game/build.rs).
    run(["cargo", "zigbuild", "--release", "-p", "kubache-launcher", "--target", MAC_TARGET,
         "--manifest-path", str(DIST / "Cargo.toml")], env)
    src = target_dir() / MAC_TARGET / "release" / "kubache-launcher"
    if not src.is_file():
        raise RuntimeError(f"binary missing: {src}")
    binary = src.read_bytes()
    check_macho_arm64_signed(binary)
    plist = PLIST.read_text(encoding="utf-8").replace("@VERSION@", launcher_version())
    dst = out / "Kubache.zip"
    if dst.exists():
        dst.unlink()
    icon = DIST / "launcher" / "icons" / "kubache-tester.icns"
    with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
        for name, mode, data in (
            ("Info.plist", 0o100644, plist),
            (f"Resources/{icon.name}", 0o100644, icon.read_bytes()),
            ("MacOS/kubache-launcher", 0o100755, binary),
        ):
            info = zipfile.ZipInfo(f"Kubache.app/Contents/{name}", date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3
            info.external_attr = mode << 16
            z.writestr(info, data)
    return dst


def parse_args(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--platform", action="append", choices=PLATFORMS,
                    help="repeatable; default: " + ", ".join(RELEASE_PLATFORMS))
    ap.add_argument("--dev", action="store_true",
                    help="skip the release check of baked.toml (placeholders allowed; never hand such a build out)")
    ap.add_argument("--release-check", action="store_true",
                    help="kept for old command lines; the check runs by default")
    ap.add_argument("--no-smoke", action="store_true", help="skip the 3 s start of the Windows exe")
    args = ap.parse_args(argv)
    args.platform = list(dict.fromkeys(args.platform)) if args.platform else list(RELEASE_PLATFORMS)
    return args


def main(argv=None) -> int:
    args = parse_args(argv)
    if "linux-x64" in args.platform:
        print("error: linux-x64 is not released yet: needs a Linux sysroot with ALSA, see spec §7", file=sys.stderr)
        return 2
    if args.dev and args.release_check:
        print("error: --dev and --release-check contradict each other", file=sys.stderr)
        return 2
    if not args.dev:
        problems = release_check()
        if problems:
            print(f"error: {BAKED} still has placeholders (--dev builds anyway, for local tests only):",
                  file=sys.stderr)
            for p in problems:
                print(f"  - {p}", file=sys.stderr)
            return 2
    for p in args.platform:
        out = DIST / "dist" / p
        out.mkdir(parents=True, exist_ok=True)
        version_file = out / "VERSION"
        version_file.unlink(missing_ok=True)  # never next to a binary it does not describe
        print(f"[{p}] building", flush=True)
        try:
            result = build_windows(out, not args.no_smoke) if p == "windows-x64" else build_macos(out)
            version_file.write_text(launcher_version() + "\n", encoding="utf-8")
        except (RuntimeError, ValueError, OSError, subprocess.SubprocessError) as e:
            print(f"[{p}] failed: {e}", file=sys.stderr)
            return 1
        print(f"[{p}] {result} ({result.stat().st_size} bytes), version {launcher_version()}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
