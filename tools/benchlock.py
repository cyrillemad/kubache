#!/usr/bin/env python3
r"""The machine lock: one line per machine for everything that loads the machine or uses the game, across all
worktrees of the project.

Two modes. measure is for performance numbers (MSPT/FPS, factory_stand.py run/ab, bench_*.py): it runs alone,
waits for every running job, and while it waits nothing newer starts, so it gets the machine as soon as the
running jobs end. shared is for builds, tests, and functional checks in the game without numbers: up to N at
once, N from KUBACHE_BENCHLOCK_SLOTS, else "benchlock.py config --slots N", default 3. A shared job can ask
for the game with --game; only one game job runs at a time, because all copies share one game folder and one
control endpoint; plain builds still pass beside it.

The default mode is measure on purpose: a bench run started without the flag would otherwise be measured
among builds and give wrong numbers with no sign of it. An exclusive default only costs waiting, which
status shows.

The lock lives outside every checkout, in <DIR>: KUBACHE_BENCHLOCK_DIR if set, else
%LOCALAPPDATA%\kubache\benchlock on Windows, else ~/.cache/kubache/benchlock.

How it works: each job leaves a ticket, <DIR>/queue/<time_ns>-<pid>.json, held under an OS lock while its
owner lives; tickets whose owner died are removed. The record says mode, game, and state. Admission happens
under the OS lock on <DIR>/held, first come first served per resource: a measure waits for every running job
and holds back everything newer; a shared job waiting for a slot holds back newer shared jobs; one waiting
only for the game holds back only newer game jobs, so builds pass it; a waiting job ahead that could start
now keeps its place.

Old clients (benchlock.py from before the modes, still in older worktrees) share the same queue: their
tickets count as measures, and they in turn wait for every older ticket, so both kinds can be in line at once.

Re-entrancy: a running job exports KUBACHE_BENCHLOCK, so a child of a holder runs inside its parent's hold
unless it asks for more (a measure under a shared job); then it queues for the difference without waiting
for its own parent.

In shared mode it sets CARGO_BUILD_JOBS to cpu_count // slots unless already set; an explicit -j still wins.

Examples:

    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from benchlock import bench_lock, run_locked
    with bench_lock("bench_mp 10p", mode="measure"):
        ...everything that talks to the game...

    run_locked(main, "bench_gears")                                   # a bench: measure
    run_locked(main, "belt_passenger", mode="shared", game=True)    # a check in the game

    python tools/benchlock.py run --mode shared -- cargo build --release
    python tools/benchlock.py run -- python tools/bench_mp.py ...
    python tools/benchlock.py status
    python tools/benchlock.py config --slots 4
"""
import argparse
import contextlib
import datetime as dt
import json
import os
import subprocess
import sys
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ENV = "KUBACHE_BENCHLOCK"
MODES = ("measure", "shared")
DEFAULT_SLOTS = 3
# After marking itself running, a job keeps the admission lock this long and looks at the line again: a ticket
# named before ours whose file appeared just after our scan is caught here, and we step back.
SETTLE = 0.2


def _lock_dir():
    """One lock per machine, outside every checkout: worktrees of the project share one line."""
    if os.environ.get("KUBACHE_BENCHLOCK_DIR"):
        return Path(os.environ["KUBACHE_BENCHLOCK_DIR"])
    if os.name == "nt" and os.environ.get("LOCALAPPDATA"):
        return Path(os.environ["LOCALAPPDATA"]) / "kubache" / "benchlock"
    return Path.home() / ".cache" / "kubache" / "benchlock"


DIR = _lock_dir()

if os.name == "nt":
    import msvcrt

    def _try_lock(f):
        try:
            f.seek(0)
            msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
            return True
        except OSError:
            return False

    def _unlock(f):
        try:
            f.seek(0)
            msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)
        except OSError:
            pass
else:
    import fcntl

    def _try_lock(f):
        try:
            fcntl.flock(f.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            return True
        except OSError:
            return False

    def _unlock(f):
        try:
            fcntl.flock(f.fileno(), fcntl.LOCK_UN)
        except OSError:
            pass


def slots():
    """How many shared jobs may run at once: KUBACHE_BENCHLOCK_SLOTS, else <DIR>/config.json, else 3."""
    value = os.environ.get("KUBACHE_BENCHLOCK_SLOTS")
    if value is None:
        with contextlib.suppress(OSError, ValueError, AttributeError):
            value = json.loads((DIR / "config.json").read_text(encoding="utf-8")).get("shared_slots")
    try:
        return max(1, int(value))
    except (TypeError, ValueError):
        return DEFAULT_SLOTS


def _open_rw(path):
    """Open for locking without truncating; a byte so msvcrt has a region to lock."""
    f = open(path, "a+b")
    if f.tell() == 0:
        f.write(b"\0")
        f.flush()
    return f


def _alive(ticket):
    """A ticket is alive while its owner holds its OS lock. A dead one is removed. A ticket under two
    seconds old counts as alive: its owner may be between creating it and locking it."""
    with contextlib.suppress(ValueError):
        if time.time_ns() - int(ticket.name.split("-")[0]) < 2_000_000_000:
            return True
    try:
        f = _open_rw(ticket)
    except OSError:
        return True  # cannot even open it: its owner has it (Windows)
    try:
        if _try_lock(f):
            _unlock(f)
            f.close()
            with contextlib.suppress(OSError):
                ticket.unlink()
            return False
        return True
    finally:
        if not f.closed:
            f.close()


def _queue():
    q = DIR / "queue"
    return sorted(p for p in q.glob("*.json")) if q.exists() else []


def _read(path):
    """A JSON record; a ticket's starts after its first (locked) byte."""
    try:
        with open(path, "rb") as f:
            if path.parent.name == "queue":
                f.seek(1)
            return json.loads(f.read().decode("utf-8"))
    except (OSError, ValueError):
        return None


def _write(f, record):
    """Our own ticket's record, after its locked first byte (Windows locks the range; readers skip it)."""
    f.seek(1)
    f.truncate()
    f.write(json.dumps(record).encode())
    f.flush()


def _tickets():
    """The live line, oldest first: (path, record). A record is None while unreadable."""
    return [(p, _read(p)) for p in _queue() if _alive(p)]


def _new(record):
    """The record if it is a two-mode client's; None for an old client's (one exclusive line) or unreadable."""
    return record if record and record.get("mode") in MODES else None


def _legacy_holder():
    """The old client holding the line, if one does: its holder.json, while it keeps <DIR>/held locked."""
    info = _read(DIR / "holder.json")
    if not info:
        return None
    f = None
    try:
        f = _open_rw(DIR / "held")
        if _try_lock(f):  # nobody holds it: the record is stale
            _unlock(f)
            return None
    except OSError:
        pass
    finally:
        if f:
            f.close()
    return info


def _admissible(me_path, me, tickets, n):
    """May `me` start now? The line is first come, first served per resource:

    * a measure runs alone: it waits for every running job, and while it waits nothing newer starts;
    * an old client's ticket counts as a measure (that is what the old line promised it);
    * a shared job waiting for a slot holds back newer shared jobs; one waiting only for the game (one game
      at a time) holds back only newer game jobs, so builds pass it;
    * a waiting job ahead that could start now keeps its place: it counts as running.
    `me`'s parent (a shared job whose child asked for more) is not counted: it only waits for the child."""
    parent = me.get("parent")
    measure, shared, game = False, 0, False
    for p, r in tickets:
        r = _new(r)
        if r and r.get("state") == "running" and p != me_path and r.get("token") != parent:
            if r["mode"] == "measure":
                measure = True
            else:
                shared += 1
                game |= bool(r.get("game"))
    if measure:
        return False
    hold_shared = hold_game = False
    for p, r in tickets:
        if p == me_path:
            break  # the line is sorted: everything after us is newer
        r = _new(r)
        if r and (r.get("state") == "running" or r.get("token") == parent):
            continue
        if not r or r["mode"] == "measure":
            return False  # a measure or an old client ahead: everything after it waits
        g = bool(r.get("game"))
        if shared < n and not hold_shared and not (g and (game or hold_game)):
            shared += 1  # it can go: keep its place
            game |= g
        else:
            hold_shared |= shared >= n or hold_shared
            hold_game |= g
    if me["mode"] == "measure":
        return shared == 0
    return shared < n and not hold_shared and not (me.get("game") and (game or hold_game))


def _covers(parent, mode, game):
    """Does a held job already cover what a child asks for?"""
    if not parent.get("mode"):
        return True  # an old client's hold is exclusive
    if parent["mode"] == "measure":
        return True
    return mode == "shared" and (not game or bool(parent.get("game")))


def _parent(token):
    """The running job a child inherited KUBACHE_BENCHLOCK from, or None."""
    for _, r in _tickets():
        r = _new(r)
        if r and r.get("token") == token and r.get("state") == "running":
            return r
    h = _legacy_holder()
    return h if h and h.get("token") == token else None


def holder():
    """The first running job (old client's or new), or None. Kept for callers of the one-line lock."""
    running = status()["running"]
    return running[0] if running else None


def waiting():
    """Live tickets, oldest first, running ones included."""
    return [r for _, r in _tickets() if r]


def status():
    """Who runs, in which mode, and who waits."""
    legacy = _legacy_holder()
    running, line = [], []
    for _, r in _tickets():
        if not r:
            continue
        r = dict(r)
        if not _new(r):
            r["mode"] = "legacy"  # an old client: exclusive
            r["state"] = "running" if legacy and legacy.get("token") == r.get("token") else "waiting"
        r.setdefault("game", False)
        (running if r.get("state") == "running" else line).append(r)
    return {"slots": slots(), "running": running, "waiting": line}


@contextlib.contextmanager
def _env_set(**values):
    old = {k: os.environ.get(k) for k in values}
    os.environ.update({k: v for k, v in values.items() if v is not None})
    try:
        yield
    finally:
        for k, v in old.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v


@contextlib.contextmanager
def bench_lock(label, mode="measure", game=False, timeout=None, poll=2.0, quiet=False):
    """Hold the machine's lock for the `with` body, in `mode` ("measure": alone; "shared": beside up to
    slots() - 1 others; `game`: a shared job that uses the game, one at a time). Waits in line; after `timeout`
    seconds (None: forever) raises TimeoutError. Re-entrant across processes through KUBACHE_BENCHLOCK: a
    child of a holder runs inside its parent's hold, unless it asks for more (a measure under a shared job),
    then it queues for the difference without waiting for its own parent."""
    if mode not in MODES:
        raise ValueError(f"mode must be one of {MODES}, not {mode!r}")
    game = bool(game) and mode == "shared"  # a measure has the game anyway
    inherited = os.environ.get(ENV)
    parent = _parent(inherited) if inherited else None
    if parent and _covers(parent, mode, game):
        yield parent
        return
    DIR.joinpath("queue").mkdir(parents=True, exist_ok=True)
    token = uuid.uuid4().hex
    record = {"label": label, "mode": mode, "game": game, "state": "waiting", "pid": os.getpid(),
              "token": token, "queued": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
              "argv": sys.argv}
    if parent:
        record["parent"] = inherited
    ticket = DIR / "queue" / f"{time.time_ns():020d}-{os.getpid()}.json"
    tf = _open_rw(ticket)
    if not _try_lock(tf):
        tf.close()
        raise RuntimeError(f"cannot lock own ticket {ticket}")
    _write(tf, record)
    start = time.monotonic()
    said = None
    try:
        while True:
            if _admit(ticket, tf, record):
                break
            if timeout is not None and time.monotonic() - start > timeout:
                raise TimeoutError(f"bench lock: still waiting after {timeout} s; running: "
                                   f"{[r['label'] for r in status()['running']]}")
            if not quiet:
                st = status()
                ahead = sum(1 for r in st["waiting"] if r.get("queued", "") <= record["queued"]
                            and r.get("token") != token)
                now = tuple(r["label"] for r in st["running"]), ahead
                if now != said:
                    print(f"benchlock: {label!r} waiting as {mode}{' +game' if game else ''} ({ahead} ahead; "
                          f"running: {', '.join(f'{r['label']!r} ({r['mode']})' for r in st['running']) or '-'})",
                          file=sys.stderr, flush=True)
                    said = now
            time.sleep(poll)
        jobs = None
        if mode == "shared" and "CARGO_BUILD_JOBS" not in os.environ:
            jobs = str(max(1, (os.cpu_count() or 4) // slots()))  # N builds side by side share the cores
        if not quiet:
            print(f"benchlock: held for {label!r} ({mode}{' +game' if game else ''})", file=sys.stderr, flush=True)
        with _env_set(**{ENV: token, "CARGO_BUILD_JOBS": jobs}):
            yield record
    finally:
        _unlock(tf)
        tf.close()
        with contextlib.suppress(OSError):
            ticket.unlink()


def _admit(ticket, tf, record):
    """One try at starting, under <DIR>/held (the admission lock; an old client keeps it while it runs)."""
    held = _open_rw(DIR / "held")
    try:
        if not _try_lock(held):
            return False
        try:
            n = slots()
            if not _admissible(ticket, record, _tickets(), n):
                return False
            record["state"] = "running"
            record["since"] = dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds")
            _write(tf, record)
            time.sleep(SETTLE)
            if _admissible(ticket, record, _tickets(), n):
                return True
            record["state"] = "waiting"
            record.pop("since", None)
            _write(tf, record)
            return False
        finally:
            _unlock(held)
    finally:
        held.close()


def run_locked(main, name, mode="measure", game=False):
    """A script's entry point under the lock: `run_locked(main, "bench_gears")` in its __main__ block (a
    bench measures; a functional check in the game passes mode="shared", game=True). The label is the name
    and the arguments; --help runs without queueing."""
    if any(a in ("-h", "--help") for a in sys.argv[1:]):
        return main()
    with bench_lock(" ".join([name] + sys.argv[1:]), mode=mode, game=game):
        return main()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run", help="run a command while holding the lock: benchlock.py run [--mode M] -- CMD ...")
    r.add_argument("--mode", choices=MODES, default="measure",
                   help="measure (default): alone on the machine; shared: beside other shared jobs")
    r.add_argument("--game", action="store_true", help="a shared job that uses the game (one game at a time)")
    r.add_argument("--label", help="what holds the lock (default: the command)")
    r.add_argument("--timeout", type=float, help="give up after this many seconds in line")
    r.add_argument("--poll", type=float, default=2.0, help="seconds between looks at the line (default 2)")
    r.add_argument("command", nargs=argparse.REMAINDER)
    sub.add_parser("status", help="who runs in which mode, and the line, as JSON")
    c = sub.add_parser("config", help="show or set the machine's settings")
    c.add_argument("--slots", type=int, help="how many shared jobs may run at once (default 3)")
    args = ap.parse_args()

    if args.cmd == "status":
        st = status()
        st["holder"] = st["running"][0] if st["running"] else None  # the one-line lock's keys, for old readers
        st["line"] = st["running"] + st["waiting"]
        print(json.dumps(st, indent=1))
        return 0
    if args.cmd == "config":
        if args.slots is not None:
            if args.slots < 1:
                ap.error("--slots must be at least 1")
            DIR.mkdir(parents=True, exist_ok=True)
            (DIR / "config.json").write_text(json.dumps({"shared_slots": args.slots}), encoding="utf-8")
        print(json.dumps({"dir": str(DIR), "shared_slots": slots()}))
        return 0
    cmd = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not cmd:
        ap.error("run needs a command after --")
    if args.game and args.mode != "shared":
        ap.error("--game goes with --mode shared (a measure has the game anyway)")
    try:
        with bench_lock(args.label or " ".join(cmd), mode=args.mode, game=args.game, timeout=args.timeout,
                        poll=args.poll):
            return subprocess.run(cmd).returncode
    except TimeoutError as e:
        print(e, file=sys.stderr)
        return 75


if __name__ == "__main__":
    sys.exit(main())
