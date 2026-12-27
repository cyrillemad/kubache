"""Measure camera motion from one MotionYard --trace directory, after the clients quit."""
import argparse
import json
import math
from pathlib import Path


def percentile(data, fraction):
    return sorted(data)[math.ceil(fraction * len(data)) - 1]


def measurements(path, radius):
    previous = None
    rail, turns = [], []
    held = longest = 0
    gaps = []
    with path.open(encoding="utf8", errors="replace") as source:
        for line in source:
            if not line.startswith("YARDPOSE "):
                continue
            row = list(map(float, line.split()[1:]))
            old, previous = previous, row
            if old is None:
                continue
            dt, da = row[0] - old[0], row[1] - old[1]
            on_rail = all(45 < r[3] < 110 and r[5] < 3 for r in (old, row))
            # Report gaps separately. A long stall can exhaust the forecast
            # even if only a few drawn intervals remain at the held pose.
            if not (0.001 < dt < 0.125 and 0.001 < da < 2.5):
                if on_rail and (dt >= 0.125 or da >= 2.5):
                    gaps.append(dict(seconds=row[0], ms=dt * 1000, x=row[3]))
                held = 0
                continue
            if on_rail:
                # Displacement per animation tick. Ignore camera clipping in the cab.
                rail.append(abs(row[3] - old[3]) / da)
                held = held + 1 if rail[-1] < 0.0001 else 0
                longest = max(longest, held)
            else:
                held = 0
            if not all(abs(math.hypot(r[3] - 10.5, r[5] - 19.5) - radius) < 0.01
                       and abs(r[4] - (89.9 if radius == 4 else 90)) < 0.02
                       for r in (old, row)):
                continue
            a, b = [math.atan2(r[5] - 19.5, r[3] - 10.5) for r in (old, row)]
            rate = math.degrees(math.remainder(b - a, math.tau)) / da
            turns.append((row[0], rate, dt * 1000, math.dist(old[6:9], row[6:9])))
    if len(rail) < 20 or len(turns) < 40:
        raise ValueError(f"Incomplete rail or bearing trace in {path}")
    rates = [abs(r[1]) for r in turns]
    # Find both full-speed directions in order. A single outlier during
    # acceleration cannot identify a reversal, so require a sustained run.
    direction, start, count = 0, 0, 0
    first = 0
    for i, (_, rate, _, _) in enumerate(turns):
        sign = 1 if rate > 7 else -1 if rate < -7 else 0
        if sign != direction:
            direction, start, count = sign, i, 0
        count += 1
        if sign and count >= 4:
            if first == -sign:
                break
            first = sign
    else:
        raise ValueError("No full-speed reversal observed")
    reversal = turns[start][0]
    window = [r for r in turns if abs(r[0] - reversal) <= 1]
    peak = max(window, key=lambda row: row[3])
    return {
        "rail_intervals": len(rail), "rail_holds": sum(v < 0.0001 for v in rail),
        "rail_over_one_block_per_tick": sum(v > 1 for v in rail),
        "rail_peak_blocks_per_tick": max(rail),
        "rail_longest_hold_intervals": longest,
        "rail_gaps": gaps,
        "rail_p95_blocks_per_tick": percentile(rail, 0.95),
        "rail_p99_blocks_per_tick": percentile(rail, 0.99),
        "bearing_intervals": len(rates), "peak_deg_per_tick": max(rates),
        "p99_deg_per_tick": percentile(rates, 0.99),
        "above_drive_plus_20pct": sum(v > 9.6 * 1.2 + 0.01 for v in rates),
        "peak_camera_step_blocks": max(r[3] for r in turns),
        "reversal_seconds": reversal,
        # The nominal maximum drive is 32 RPM. This also exposes time
        # quantization and the deliberate extra speed used to recover phase.
        "reversal_max_excess_blocks": max(
            r[3] - radius * math.radians(9.6) * r[2] / 50 for r in window
        ),
        "reversal_peak_camera_step_blocks": peak[3],
        "reversal_peak_interval_ms": peak[2],
    }, turns


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    values = {}
    for role, radius in (("host", 2), ("guest", 4)):
        metrics, points = measurements(args.directory / role / "ctl.log", radius)
        print(role, json.dumps(metrics))
        values[role] = dict(metrics=metrics, turns=points)
    (args.directory / "motion.json").write_text(json.dumps(values), encoding="utf8")


if __name__ == "__main__":
    main()
