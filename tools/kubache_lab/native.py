"""Versioned JSON protocol on the child process's standard streams."""
import json
from pathlib import Path
import queue
import re
import shutil
import time

PREFIX = "KUBACHE_LAB/1 "
BLUEPRINTS = Path("world/generated/kubache_lab/structures")


def blueprint_name(name):
    if not re.fullmatch(r"[a-z0-9_-]{1,64}", name):
        raise ValueError("expected a simple lowercase blueprint name")
    return name


def stage_blueprints(dest, paths):
    for path in paths:
        path = Path(path)
        if path.suffix != ".nbt":
            raise ValueError("expected a .nbt structure")
        target = dest / BLUEPRINTS / (blueprint_name(path.stem) + ".nbt")
        target.parent.mkdir(parents=True, exist_ok=True)
        with path.open("rb") as source, target.open("xb") as out:
            shutil.copyfileobj(source, out)


class NativeWorld:
    def __init__(self, proc, lines, dest=None):
        self.dest = dest
        self.proc = proc
        self.lines = lines
        self.pending = []
        self.tick = self.checks = 0
        self._state(self._request("status"))

    def _request(self, op, **payload):
        request = json.dumps(dict(op=op, **payload), allow_nan=False)
        self.proc.stdin.write(request + "\n")
        self.proc.stdin.flush()
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            try:
                line = self.lines.get(timeout=max(0, deadline - time.monotonic()))
            except queue.Empty:
                break
            if line is None:
                raise RuntimeError(f"server stopped during {op}")
            if line.startswith(PREFIX):
                response = json.loads(line[len(PREFIX):])
                if "error" in response:
                    raise RuntimeError(f"{op}: {response}")
                return response
        raise TimeoutError(f"{op}: expected {PREFIX} from a --features test-lab build")

    def _state(self, response, ticks=None):
        stats = response["metrics"]
        if (stats["ledger"] != 1 or stats["mismatches"] or stats["efficient"] != 1
                or (ticks is not None and (
                    (ticks > 0 and not stats["held"]) or response["ticks"] != ticks
                    or response["tick"] - self.tick != ticks
                    or stats["checks"] - self.checks != ticks))):
            raise RuntimeError(f"invalid simulation state: {response}")
        self.tick = response["tick"]
        self.checks = stats["checks"]
        self.metrics = stats

    def fill(self, start, end, block):
        self.pending.append(dict(kind="fill", start=start, end=end, block=block))

    def set_block(self, pos, block):
        self.pending.append(dict(kind="set", pos=pos, block=block))

    def drop(self, pos, item, count=1):
        self.pending.append(dict(kind="drop", pos=pos, item=item, count=count))

    def put(self, pos, slot, item, count=1):
        """Replace a container slot for fixture setup, using the game's item command."""
        self.pending.append(dict(kind="put", pos=pos, slot=slot, item=item, count=count))

    def flush(self):
        if self.pending:
            result = self._request("edit", edits=self.pending)
            if result["applied"] != len(self.pending) or result["tick"] != self.tick:
                raise RuntimeError(f"incomplete edits: {result}")
            self.pending.clear()

    def _read(self, op, **payload):
        self.flush()
        result = self._request(op, **payload)
        if result["tick"] != self.tick:
            raise RuntimeError("world advanced during read")
        return result[op]

    def _bot(self, action, **options):
        self.flush()
        response = self._request("bot", command=dict(action=action, **options))
        if response["tick"] != self.tick:
            raise RuntimeError("world advanced during bot command")
        return response["players"]

    def spawn_bot(self, name, pos):
        return self._bot("spawn", name=name, pos=pos)

    def order_bot(self, name, mode, target=""):
        return self._bot("order", name=name, mode=mode, target=target)

    def bots(self):
        return self._bot("list")

    def remove_bot(self, name):
        return self._bot("remove", name=name)

    def summon_mob(self, kind, pos, *, stationary=False):
        return self._bot("summon", kind=kind, pos=pos, stationary=stationary)

    def blocks(self, positions):
        return self._read("blocks", positions=positions)

    def timing(self, pos):
        """Read current chunk eligibility and hopper delay without a tick."""
        result = self._read("timing", pos=pos)
        if result["pos"] != list(pos):
            raise RuntimeError("wrong timing position")
        return result

    def inspect(self, positions):
        """Read loaded block, physical slots and mod state in the requested order."""
        positions = [list(p) for p in positions]
        rows = self._read("inspect", positions=positions)
        if [row["pos"] for row in rows] != positions:
            raise RuntimeError("inspector returned wrong positions")
        return rows

    def items(self, minimum, maximum):
        return self._read("items", min=minimum, max=maximum)

    def capture_blueprint(self, name, origin, size, *, library=None):
        """Save a structure under the instance root and optionally export a durable copy."""
        name = blueprint_name(name)
        self.flush()
        result = self._request("capture", name=name, origin=origin, size=size)
        if result["tick"] != self.tick or result["size"] != list(size):
            raise RuntimeError("inconsistent capture")
        if library is not None:
            source = self.dest / BLUEPRINTS / (name + ".nbt")
            target = Path(library) / source.name
            target.parent.mkdir(parents=True, exist_ok=True)
            with source.open("rb") as src, target.open("xb") as out:
                shutil.copyfileobj(src, out)
        return result

    def deploy_blueprint(self, name, origins):
        """Place a batch at absolute minimum corners, refusing occupied volumes."""
        name = blueprint_name(name)
        origins = list(origins)
        self.flush()
        result = self._request("deploy", name=name, origins=origins)
        if result["tick"] != self.tick or result["copies"] != len(origins):
            raise RuntimeError("incomplete deployment")
        return result

    def timeline(self, positions, *, ticks, assertions=()):
        """Record changes until the budget expires or an invariant fails."""
        if type(ticks) is not int or not 1 <= ticks <= 1_000_000:
            raise ValueError("invalid timeline budget")
        positions = [list(pos) for pos in positions]
        spec = dict(positions=positions, assertions=list(assertions))
        self.flush()
        result = self._request("step", ticks=ticks, timeline=spec)
        ran = result["ticks"]
        recording = result["timeline"]
        failure = recording["failure"]
        if (type(ran) is not int or not 0 <= ran <= ticks
                or (failure is None and ran != ticks)
                or (failure is not None and failure["tick"] != result["tick"])):
            raise RuntimeError("inconsistent timeline stop")
        previous = self.tick - 1
        events = recording["events"]
        if not events and (not failure or "reason" not in failure):
            raise RuntimeError("missing initial snapshot")
        for i, event in enumerate(events):
            rows = [row["pos"] for row in event["rows"]]
            if (not previous < event["tick"] <= result["tick"]
                    or not rows or any(pos not in positions for pos in rows)
                    or len({tuple(pos) for pos in rows}) != len(rows)
                    or (i == 0 and (event["tick"] != self.tick or rows != positions))):
                raise RuntimeError("invalid timeline event")
            previous = event["tick"]
        self._state(result, ran)
        return result

    def wait_until(self, pos, condition, *, ticks):
        """Return the first matching inspection, or the last one with matched=False."""
        if type(ticks) is not int or not 1 <= ticks <= 1_000_000:
            raise ValueError("invalid wait budget")
        self.flush()
        result = self._request("step", ticks=ticks, until=dict(pos=pos, condition=condition))
        ran = result["ticks"]
        if (type(ran) is not int or not 0 <= ran <= ticks
                or type(result.get("matched")) is not bool
                or (not result["matched"] and ran != ticks)
                or result["row"]["pos"] != list(pos)):
            raise RuntimeError(f"invalid watch result: {result}")
        self._state(result, ran)
        return result

    def step(self, ticks):
        self.flush()
        result = self._request("step", ticks=ticks)
        self._state(result, ticks)
        return result["elapsed_ns"] / (ticks * 1_000_000)

    def sample(self, ticks, windows):
        warmup = self.step(ticks)
        samples = [self.step(ticks) for _ in range(windows)]
        return dict(warmup=warmup, mspt=samples, tick=self.tick, checks=self.checks,
                    held=self.metrics["held"], profile=self.metrics)
