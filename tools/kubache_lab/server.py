"""Local dedicated server adapter. Only a disposable copy receives commands."""
import os
import queue
import re
import subprocess
import threading
import time
from contextlib import contextmanager

import bench_factory_live as live
from .native import NativeWorld, PREFIX, stage_blueprints


def coordinates(pos):
    x, y, z = pos
    return f"{x} {y} {z}"


class World:
    def __init__(self, proc, lines):
        self.proc = proc
        self.lines = lines
        self.pending = []
        self.tick = self.checks = self.held = 0

    def _send(self, command):
        if "\n" in command or "\r" in command:
            raise ValueError("expected one command")
        self.proc.stdin.write(command + "\n")
        self.proc.stdin.flush()

    def _wait(self, pattern):
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            try:
                line = self.lines.get(timeout=max(0, deadline - time.monotonic()))
            except queue.Empty:
                break
            if line is None:
                raise RuntimeError(f"server stopped before {pattern}")
            match = re.search(pattern, line)
            if match:
                return match
        raise TimeoutError(pattern)

    def _edit(self, command, acknowledgement):
        self._send(command)
        self.pending.append((command, acknowledgement))

    def fill(self, start, end, block):
        self._edit(f"fill {coordinates(start)} {coordinates(end)} {block}",
                   r"Successfully filled \d+ block")

    def set_block(self, pos, block):
        self._edit(f"setblock {coordinates(pos)} {block}",
                   "Changed the block at " + re.escape(", ".join(map(str, pos))) + r"\b")

    def drop(self, pos, item, count=1):
        if not 1 <= count <= 64 or not re.fullmatch(r"[a-z0-9_.-]+:[a-z0-9_./-]+", item):
            raise ValueError((item, count))
        data = f'{{Item:{{id:"{item}",count:{count}}},PickupDelay:32767s}}'
        self._edit(f"summon item {coordinates(pos)} {data}", "Summoned new ")

    def _flush(self):
        if not self.pending:
            return
        # Fence the batch while frozen. Never time a partially constructed rig.
        self._send("time query gametime")
        for command, pattern in self.pending:
            reply = self._wait(r"System chat: (.*)")[1]
            if not re.match(pattern, reply):
                raise RuntimeError(f"{command}: {reply}")
        if int(self._wait(r"game time is (\d+)")[1]) != self.tick:
            raise RuntimeError("world advanced during edit")
        self.pending.clear()

    def _state(self, ticks=None):
        self._send("create_chunkload info")
        self._send("create_debug ledger")
        self._send("time query gametime")
        held = int(self._wait(live.TICKETS)[1])
        checks, errors = map(int, self._wait(r"ledger: checks (\d+), mismatches (\d+)").groups())
        tick = int(self._wait(r"game time is (\d+)")[1])
        if errors or (ticks is not None and (
                not held or tick - self.tick != ticks or checks - self.checks != ticks)):
            raise RuntimeError(f"bad tick/ledger: requested={ticks}, tick={tick}, "
                               f"checks={checks}, errors={errors}, held={held}")
        self.tick, self.checks, self.held = tick, checks, held

    def step(self, ticks):
        if type(ticks) is not int or ticks <= 0:
            raise ValueError(ticks)
        self._flush()
        self._send(f"tick sprint {ticks}")
        ms = float(self._wait(r"Sprint completed with .*?or ([0-9.]+) ms")[1])
        self._state(ticks)
        return ms

    def sample(self, ticks, windows):
        warmup = self.step(ticks)
        samples = [self.step(ticks) for _ in range(windows)]
        profile = live.verify_profile(self._send, self._wait, "efficient")
        return dict(warmup=warmup, mspt=samples, tick=self.tick, checks=self.checks,
                    held=self.held, profile=profile)


@contextmanager
def server(config, game, dest, log, *, native=True, blueprints=()):
    live.prepare(config, dest)
    stage_blueprints(dest, blueprints)
    env = dict(os.environ, SUNRISE_HOME=str(config.home), SUNRISE_STILL="1",
               KUBACHE_TEST_LAB="1" if native else "0",
               KUBACHE_FACTORY="new", KUBACHE_FACTORY_PROFILE="efficient",
               KUBACHE_FACTORY_LEDGER="1", KUBACHE_CREATE_PROBE="0",
               KUBACHE_MATH_LIVE="0", KUBACHE_MATH_SHADOW="0", KUBACHE_FLOW_EXEC="0",
               KUBACHE_FLOW_ROUTE="0", KUBACHE_FLOW_SERVER="0")
    args = [str(game), "--resources", str(config.resources), "--dedicated", "--nogui",
            "--port", "28744", "--world", "world"]
    lines = queue.Queue()
    with subprocess.Popen(args, cwd=dest, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          text=True, encoding="utf8", errors="replace") as proc:
        def drain():
            try:
                for line in proc.stdout:
                    log.write(line)
                    if native and not line.startswith(PREFIX):
                        continue
                    lines.put(line)
            finally:
                lines.put(None)

        reader = threading.Thread(target=drain, daemon=True)
        reader.start()
        try:
            if native:
                world = NativeWorld(proc, lines, dest)
                yield world
                world.flush()
            else:
                world = World(proc, lines)
                world._wait(r"Done \(")
                world._send("tick freeze")
                world._wait("The game is frozen")
                world._state()
                yield world
                world._flush()
                world._send("save-all flush")
                world._wait("Saved the game")
        finally:
            try:
                if proc.poll() is None:
                    if native:
                        proc.stdin.close()
                    else:
                        world._send("stop")
                    proc.wait(timeout=80)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()
                reader.join(timeout=10)
        if proc.returncode:
            raise RuntimeError(f"server exit {proc.returncode}")
