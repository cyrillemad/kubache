"""Versioned JSON protocol on the child process's standard streams."""
import json
import queue
import time

PREFIX = "KUBACHE_LAB/1 "


class NativeWorld:
    def __init__(self, proc, lines):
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
                    not stats["held"] or response["ticks"] != ticks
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

    def blocks(self, positions):
        return self._read("blocks", positions=positions)

    def inspect(self, positions):
        """Read loaded block, physical slots and mod state in the requested order."""
        positions = [list(p) for p in positions]
        rows = self._read("inspect", positions=positions)
        if [row["pos"] for row in rows] != positions:
            raise RuntimeError("inspector returned wrong positions")
        return rows

    def items(self, minimum, maximum):
        return self._read("items", min=minimum, max=maximum)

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
