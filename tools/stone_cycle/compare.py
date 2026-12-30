"""Compare the offline Rust graph with physical Alpha observations (English console)."""
import argparse
import csv
from pathlib import Path
import re
import statistics
import subprocess

from replay import CONTROL, FREEZE, THAW, OUTPUTS, SAMPLES

PRODUCTS = ["stone", "stone_bricks", "gravel", "sand", "andesite", "bricks", "brick"]
FIELDS = ["tick", *PRODUCTS, "clay_in", "cooking", "fan_timer", "receiver_mb"]
# The fan is installed before 550 drive and 420 well warmup ticks. Its
# cooldown goes 30..0 inclusive (CreateWorld::fan_turn).
WARMUP = 550 + 420
PERIOD = 31


def observations(log, control=False):
    samples = CONTROL if control else SAMPLES
    _, marker, run = log.rpartition("train 1 to Terminal and back to Quarry: true")
    if not marker:
        raise ValueError("missing shuttle")
    chunks = re.split(r"The game time is (\d+) tick", run)
    if len(chunks) < 3:
        raise ValueError("missing initial game time")
    start = int(chunks[1])
    blocks = {}
    for t, section in zip(chunks[1::2], chunks[2::2]):
        blocks.setdefault(int(t) - start, section)
    if set(samples) - blocks.keys():
        raise ValueError("missing physical checkpoints")
    for tick in samples:
        section = blocks[tick]
        def block(x, y, z=-2308):
            prefix = f"{x}, {y}, {z} has the following block data: "
            if prefix not in section:
                raise ValueError(f"missing {x} {y} {z} at tick {tick}")
            return section.split(prefix, 1)[1].splitlines()[0]
        def count(row, item):
            return sum(map(int, re.findall(
                rf'count: (\d+), Slot: \d+b, id: "minecraft:{item}"', row)))
        if block(715, 111) != "-48.0f":
            raise ValueError(f"fan stopped at {tick}")
        if not control and tick in (FREEZE, THAW) and "Changed the block at 714, 111, -2308" not in section:
            raise ValueError(f"missing external event at {tick}")
        slots = [count(block(*p), k) for p, k in zip(OUTPUTS, PRODUCTS)]
        furnace = block(713, 107)
        fired = re.search(r'RecipesUsed: \{"minecraft:brick": (\d+)', furnace)
        delivered = (int(fired[1]) if fired else 0) + count(furnace, "clay_ball")
        timer = re.search(r"FanProcessingTime: (-?\d+)", section)
        fuel = int(re.search(r"Amount: (\d+)", block(688, 64, -2314))[1])
        cooking = int(re.search(r"cooking_time_spent: (\d+)", furnace)[1])
        yield [tick, *slots, delivered, cooking, int(timer[1]) if timer else -1, fuel]


def inputs(rows, instant, control=False):
    def seen(t):
        return t if instant else t + (-(WARMUP + t)) % PERIOD
    off, on = (0, 0) if control else (seen(FREEZE), seen(THAW))
    samples = {r[0] for r in rows}
    deliveries = {}
    previous = clay = 0
    for row in rows:
        t, delivered, cooking = row[0], row[-4], row[-3]
        if delivered != clay:
            if delivered != clay + 1:
                raise ValueError(f"ambiguous clay delivery at {t}")
            # Offline only. If the furnace started within this sample window,
            # use its observed age. A queued item is visible by the sample.
            arrival = t - cooking if t - cooking > previous else t
            deliveries[arrival] = delivered
            clay = delivered
        previous = t
    clay = 0
    for t in sorted((samples | deliveries.keys() | {off, on}) - {0}):
        clay = deliveries.get(t, clay)
        yield f"{t} {int(not off <= t < on)} {clay}\n"


def simulate(exe, rows, control, instant=False, tickwise=False):
    args = [exe] + (["--tickwise"] if tickwise else [])
    result = subprocess.run(args, input="".join(inputs(rows, instant, control)), text=True,
                            capture_output=True, check=True)
    predictions = {}
    for line in result.stdout.splitlines():
        t, *values = map(int, line.split())
        predictions[t] = values
    stats = re.search(r"(\d+) group intervals, (\d+) ns", result.stderr)
    return predictions, int(stats[1]), int(stats[2])


def compare(exe, rows, repeat, control=False):
    samples = CONTROL if control else SAMPLES
    if [r[0] for r in rows] != samples:
        raise ValueError("incomplete or unordered run")
    model, groups, _ = simulate(exe, rows, control)
    baseline, steps, _ = simulate(exe, rows, control, tickwise=True)
    if model != baseline:
        raise ValueError("event and per-tick graph disagree")
    print(f"{len(rows)} samples, group intervals: {groups} event / {steps} per-tick")
    for i, key in enumerate(PRODUCTS):
        delta = [(r[0], model[r[0]][i] - r[i+1]) for r in rows if model[r[0]][i] != r[i+1]]
        print(f"{key:14} mismatches {len(delta):2}, first (tick, model - world) {delta[:3]}")
    if not control:
        direct, _, _ = simulate(exe, rows, control, instant=True)
        for name, output in [("immediate", direct), ("periodic", model)]:
            errors = [abs(output[r[0]][-1]-1-r[-2]) for r in rows
                      if r[-2] >= 0 and FREEZE <= r[0] <= THAW]
            print(f"{name} max fan timer error during ice: {max(errors)}")
    for t in ([1050, 2550, 4950, 6580] if control else [1000, 1100, 2500, 2600, 6580, 8830]):
        observed = rows[samples.index(t)]
        print(t, "products", model[t][:7], "world", observed[1:8],
              "fan timer", model[t][-1]-1, "world", observed[-2])
    # Receiver isolated while train is away. One mB/t for the burner plus
    # 3 * .05 mB/t engine. Compare integer readings allowing fractional debt.
    away = [r for r in rows if 500 <= r[0] <= 4950]
    error = max(abs((away[0][-1]-r[-1])*20 - 23*(r[0]-500)) for r in away)
    print(f"receiver max error, ticks 500..4950: {error / 20:g} mB")
    if repeat:
        for mode in (False, True):
            times = [simulate(exe, rows, control, tickwise=mode)[2] for _ in range(repeat)]
            print("tickwise" if mode else "events", "median advance_to (us):",
                  statistics.median(times)/1000)
    if model[rows[-1][0]][:7] != rows[-1][1:8] or model[rows[-1][0]][7] != 32:
        raise ValueError("end balance mismatch")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--control", action="store_true", help="independent run without ice")
    parser.add_argument("--log", type=Path)
    parser.add_argument("--export", type=Path)
    parser.add_argument("--repeat", type=int, default=0)
    args = parser.parse_args()
    if args.log:
        rows = list(observations(args.log.read_text(encoding="utf8"), args.control))
    else:
        with Path(__file__).with_name("control.csv" if args.control else "alpha.csv").open() as f:
            data = csv.reader(f)
            if next(data) != FIELDS:
                raise ValueError("unexpected trace format")
            rows = [list(map(int, row)) for row in data]
    if args.export:
        with args.export.open("w", newline="") as f:
            out = csv.writer(f, lineterminator="\n")
            out.writerow(FIELDS)
            out.writerows(rows)
    compare(args.exe.resolve(), rows, args.repeat, args.control)
