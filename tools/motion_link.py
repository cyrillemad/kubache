"""Isolated MotionYard guest link. Delay whole TCP streams in order on loopback."""
import asyncio
import random
import statistics
import time
from concurrent.futures import Future
from contextlib import contextmanager
from threading import Thread


@contextmanager
def guest_link(port, rtt_ms, jitter_ms, *, upstream=None):
    """An optional threading.Event holds guest packets while cleared, e.g. for prediction tests."""
    if rtt_ms == jitter_ms == 0 and upstream is None:
        yield port
        return
    ready = Future()
    samples = {"up": [], "down": []}

    async def relay(src, dst, direction):
        rng = random.Random(31415 if direction == "up" else 92653)
        pending = asyncio.Queue(maxsize=256)

        async def receive():
            while True:
                data = await src.read(65536)
                stamp = time.monotonic()
                wait = max(0, rtt_ms / 2 + rng.uniform(-jitter_ms, jitter_ms)) / 1000
                await pending.put((stamp, wait, data))
                if not data:
                    break

        async def deliver():
            while True:
                stamp, wait, data = await pending.get()
                await asyncio.sleep(max(0, stamp + wait - time.monotonic()))
                if not data:
                    dst.close()
                    break
                if direction == "up" and upstream is not None and not upstream.is_set():
                    if not await asyncio.to_thread(upstream.wait, 15):
                        raise TimeoutError("Guest traffic remained paused")
                samples[direction].append((time.monotonic() - stamp) * 1000)
                dst.write(data)
                await dst.drain()

        await asyncio.gather(receive(), deliver())

    async def serve():
        async def handle(reader, writer):
            remote = None
            try:
                server, remote = await asyncio.open_connection("127.0.0.1", port)
                await asyncio.gather(relay(reader, remote, "up"), relay(server, writer, "down"))
            except ConnectionError:
                pass  # One client may quit first.
            finally:
                writer.close()
                if remote:
                    remote.close()

        stop = asyncio.Event()
        async with await asyncio.start_server(handle, "127.0.0.1", 0) as listener:
            ready.set_result((listener.sockets[0].getsockname()[1],
                              asyncio.get_running_loop(), stop))
            await stop.wait()

    def run():
        try:
            asyncio.run(serve())
        except Exception as exc:
            if not ready.done():
                ready.set_exception(exc)
            else:
                raise

    thread = Thread(target=run, daemon=True)
    thread.start()
    local, loop, stop = ready.result(timeout=10)
    try:
        yield local
    finally:
        loop.call_soon_threadsafe(stop.set)
        thread.join(timeout=5)
        for direction, delays in samples.items():
            if delays:
                print("relay", direction, len(delays), "median_ms",
                      round(statistics.median(delays), 2), flush=True)
