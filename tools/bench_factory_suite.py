"""One local run for the stone graph, offline handoff and loaded Create workloads.

Use the same local inputs as bench_factory_live. Results are separated by workload
and units. A failed conservation or admission check stops the suite before ranking.
"""
import argparse
import json
from pathlib import Path
import re
import statistics
import subprocess
import sys

import bench_factory_live as live
import benchlock


def graph(exe, control, output):
    command = [sys.executable, "-B", str(Path(__file__).with_name("stone_cycle") / "compare.py"),
               str(exe), "--repeat", "11"]
    if control:
        command.append("--control")
    log = subprocess.check_output(command, text=True)
    (output / ("control.txt" if control else "ice.txt")).write_text(log, encoding="utf8")
    times = dict(re.findall(r"^(events|tickwise) median advance_to \(us\): ([0-9.]+)", log, re.M))
    mismatches = dict(re.findall(r"^(\w+) +mismatches +(\d+)", log, re.M))
    if len(mismatches) != 7:
        raise RuntimeError("missing product comparisons")
    return dict(events_us=float(times["events"]), tickwise_us=float(times["tickwise"]),
                mismatches={k: int(v) for k, v in mismatches.items()})


def shared_press(binary, output):
    """Use a matching Create test binary. The independent reference runs real belt stores."""
    command = [str(binary.resolve()), "measure_shared_supply", "--ignored", "--nocapture",
               "--test-threads=1"]
    run = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (output / "shared-press.txt").write_text(run.stdout, encoding="utf8")
    run.check_returncode()
    match = re.search(r"shared ticks=(\d+) reference_ns=(\d+) graph_ns=(\d+) steps=(\d+)", run.stdout)
    if not match or "test result: ok. 1 passed" not in run.stdout:
        raise RuntimeError("missing shared press comparison, check the Create test binary")
    return dict(zip(("ticks", "reference_ns", "graph_ns", "steps"), map(int, match.groups())))


def signature(result):
    return [(s["tick"], s["tickets"], s["checks"], s.get("stock"))
            for s in [result["warm"], *result["samples"]]]


def summarize(results):
    if any(signature(row) != signature(results[0]) for row in results):
        raise RuntimeError("time, chunk tickets, ledger coverage or per-line inventory diverged")
    summary = {}
    for mode in sorted({row["mode"] for row in results}):
        runs = [r for r in results if r["mode"] == mode]
        times = [statistics.mean(s["mspt"] for s in r["samples"]) for r in runs]
        summary[mode] = dict(mspt=statistics.median(times), runs_mspt=times)
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workshop", required=True, type=Path, help="release stone_workshop executable")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--graph-only", action="store_true")
    parser.add_argument("--shared-tests", type=Path,
                        help="Create lib test executable with math-shadow, for the shared diesel scenario")
    for name in ("game", "resources", "home", "snapshot", "seeds", "eula"):
        parser.add_argument("--" + name, type=Path)
    parser.add_argument("--press", type=int, nargs=4, metavar=("X", "Y", "Z", "COUNT"))
    parser.add_argument("--paired", action="store_true",
                        help="also place opposing press pairs with a common output (even COUNT)")
    parser.add_argument("--split", action="store_true",
                        help="compare loaded and unloaded pairs sharing an odd input stock (even COUNT)")
    parser.add_argument("--repeat", type=int, default=2, help="loaded runs per mode, alternating order")
    args = parser.parse_args()
    if not args.graph_only and (not all((args.game, args.resources, args.home, args.snapshot,
                                        args.seeds, args.eula, args.press)) or args.press[3] < 1):
        parser.error("server runs require all local inputs and --press with a positive count")
    if (args.paired or args.split) and (args.graph_only or args.press[3] % 2):
        parser.error("--paired and --split require an even number of presses and server inputs")
    if args.repeat < 1:
        parser.error("positive --repeat required")
    args.output.mkdir(parents=True)
    data = {"complete": False, "graph_only": args.graph_only, "graph": {}, "loaded": {}}

    def save():
        (args.output / "summary.json").write_text(json.dumps(data, indent=2), encoding="utf8")

    for control in (False, True):
        data["graph"]["control" if control else "ice"] = graph(args.workshop, control, args.output)
        save()
    if args.shared_tests:
        data["shared_press"] = shared_press(args.shared_tests, args.output)
        save()
    if not args.graph_only:
        press = args.press
        args.supply = 12
        offline = live.run(args, args.output / "offline", "offline")
        data["offline"] = offline["samples"]
        data["drain"] = offline["drain"]
        save()
        if args.paired:
            args.press = [*press[:3], press[3] // 2]
            paired = live.run(args, args.output / "paired", "paired")
            data["paired"] = paired["samples"]
            data["paired_drain"] = paired["drain"]
            save()
        if args.split:
            args.press = [*press[:3], press[3] // 2]
            control = live.run(args, args.output / "split-control", "split-control")
            split = live.run(args, args.output / "split", "split")
            if live.split_signature(control) != live.split_signature(split):
                raise RuntimeError("shared source diverged from loaded Create")
            data["split"] = {"loaded": control["samples"], "offline": split["samples"]}
            save()
        for label, args.press, args.supply in (("world", None, 64), ("single", press, 1),
                                               ("continuous", press, 64)):
            runs = []
            modes = ["base", "shadow", "live"]
            for i in range(args.repeat):
                for mode in modes:
                    run = live.run(args, args.output / f"{label}-{i}-{mode}", mode)
                    if mode == "live" and label == "continuous" and not any(
                            w.get("factory.live_admitted", 0) > 0 for w in run["probe"]):
                        raise RuntimeError("no live press admission in continuous scenario")
                    runs.append(run)
                    summarize(runs)
                modes.reverse()
            data["loaded"][label] = summarize(runs)
            save()
    data["complete"] = True
    save()
    print(args.output / "summary.json")


if __name__ == "__main__":
    benchlock.run_locked(main, "bench_factory_suite")
