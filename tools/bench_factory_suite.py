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


def single_trace(binary, output, test):
    command = [str(binary.resolve()), test, "--ignored", "--nocapture", "--test-threads=1"]
    run = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    output.write_text(run.stdout, encoding="utf8")
    run.check_returncode()
    if "test result: ok. 1 passed" not in run.stdout:
        raise RuntimeError(f"expected one {test} comparison, check the test binary")
    return run.stdout


def connected_transport(log):
    rows = re.findall(r"route lines=(\d+) ticks=(\d+) transfers=(\d+) delivered=(\d+) "
                      r"skipped_line_ticks=(\d+)", log)
    if len(rows) != 1:
        raise RuntimeError("missing connected belt trace")
    lines, ticks, transfers, delivered, skipped = map(int, rows[0])
    if (lines, transfers, delivered) != (125, 124 * 8, 36) or not 0 < skipped < ticks * lines:
        raise RuntimeError("incomplete connected belt trace")
    forecasts = re.findall(r"forecast hops=(\d+) spans=(\d+) initial=(\d+) resumed=(\d+) "
                           r"actual=(\d+) delivered_at=(\d+) cancelled=(\d+) missed=(\d+) executed=(\d+)", log)
    if len(forecasts) != 1:
        raise RuntimeError("missing single-stack forecast")
    hops, spans, initial, resumed, actual, delivered_at, cancelled, missed, executed = map(int, forecasts[0])
    if ((hops, spans, cancelled, missed) != (lines - 1, 2, 1, 0)
            or executed <= 0 or resumed != initial + 9 or actual != resumed or delivered_at <= actual):
        raise RuntimeError("unexpected arrival after drive pause or blocked exit")
    return dict(lines=lines, ticks=ticks, transfers=transfers, delivered=delivered,
                skipped_line_ticks=skipped,
                forecast=dict(hops=hops, spans=spans, initial=initial, resumed=resumed,
                              actual=actual, delivered_at=delivered_at, cancelled=cancelled,
                              missed=missed, executed=executed))


def closed_fuel(log):
    rows = re.findall(r"closed ticks=(\d+) boundaries=(\d+) stops=(\d+) starts=(\d+) "
                      r"moved=(\d+) burned=(\d+) tank=(\d+) andesite=(\d+)", log)
    if len(rows) != 1:
        raise RuntimeError("missing closed fuel trace")
    ticks, boundaries, stops, starts, moved, burned, tank, output = map(int, rows[0])
    if (ticks != 72000 or not 0 < boundaries < ticks or not starts or stops != starts + 1
            or moved + 1 != burned + tank or tank or output != 10000):
        raise RuntimeError("closed fuel trace did not conserve fuel or output")
    return dict(ticks=ticks, boundaries=boundaries, stops=stops, starts=starts,
                moved=moved, burned=burned, tank=tank, andesite=output)


def server_transport(log):
    rows = re.findall(r"server_free read=([01]) normal_us=(\d+) projected_us=(\d+) skipped=(\d+)", log)
    if [r for r, *_ in rows] != ["0", "1"] or any(int(n) != 11815 for *_, n in rows):
        raise RuntimeError("incomplete free belt timing or unexpected wake schedule")
    return [dict(read_each_tick=bool(int(read)), normal_us=int(normal),
                 projected_us=int(projected), skipped_line_ticks=int(skipped))
            for read, normal, projected, skipped in rows]


def clock_spread(log):
    rows = re.findall(r"screens=50 jitter=([01]) raw_p95_blocks=([0-9.]+) "
                      r"sync_p95_blocks=([0-9.]+) requests=(\d+)", log)
    if [j for j, *_ in rows] != ["0", "1"]:
        raise RuntimeError("missing display clock comparison")
    results = []
    for jitter, raw, synced, requests in rows:
        if not 0 <= float(synced) < float(raw) or int(requests) == 0:
            raise RuntimeError("display clock did not reduce position spread")
        results.append(dict(jitter_ticks=int(jitter), raw_p95_blocks=float(raw),
                            sync_p95_blocks=float(synced), requests=int(requests)))
    return results


def lazy_display(log, snapshot_bytes):
    rows = re.findall(r"visible=(\d+) normal_us=(\d+) lazy_us=(\d+) checks=(\d+) "
                      r"normal_bytes=(\d+) lazy_bytes=(\d+)", log)
    if [int(v) for v, *_ in rows] != [0, 13, 125]:
        raise RuntimeError("missing client visibility comparison")
    results = []
    for v, normal, lazy, checks, base_bytes, lazy_bytes in rows:
        if int(checks) != int(v) * 800:
            raise RuntimeError("incomplete display trace")
        if int(base_bytes) != int(lazy_bytes) or int(base_bytes) != snapshot_bytes + 10 * (8 + 16):
            raise RuntimeError("unexpected snapshot or clock payload")
        results.append(dict(visible_lines=int(v), normal_us=int(normal), lazy_us=int(lazy),
                            checks=int(checks), normal_bytes=int(base_bytes), lazy_bytes=int(lazy_bytes)))
    return results


def transport(binary, output):
    """Synthetic position equivalence. Timings exclude network and frame rendering."""
    command = [str(binary.resolve()), "net::flow::compare_transport", "--exact", "--ignored",
               "--nocapture", "--test-threads=1"]
    run = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (output / "transport.txt").write_text(run.stdout, encoding="utf8")
    run.check_returncode()
    header = re.search(r"server lines=125 stacks=1000 ticks=100 tick_loop_us=(\d+) "
                       r"anchor_and_end_only_us=(\d+) initial_snapshot_bytes=(\d+)", run.stdout)
    rows = re.findall(r"viewers=(\d+) replica_view_us=(\d+) axial_only_us=(\d+) checks=(\d+)", run.stdout)
    if not header or [int(v) for v, *_ in rows] != [0, 1, 10, 50] or "1 passed" not in run.stdout:
        raise RuntimeError("missing transport comparison, check the factory test binary")
    if any(int(n) != 100000 * int(v) for v, _, _, n in rows):
        raise RuntimeError("transport trace was incomplete")
    return dict(clock_50_clients=clock_spread(run.stdout),
                lazy_display=lazy_display(run.stdout, int(header[3])),
                tick_loop_us=int(header[1]), anchor_and_end_only_us=int(header[2]),
                initial_snapshot_bytes=int(header[3]),
                clients=[dict(viewers=int(v), replica_view_us=int(r), axial_only_us=int(a),
                              checks=int(n)) for v, r, a, n in rows])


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
    parser.add_argument("--flow-tests", type=Path,
                        help="release factory test executable for client and server transport comparisons")
    parser.add_argument("--shared-tests", type=Path,
                        help="Create lib test executable with math-shadow, for shared diesel and connected belts")
    for name in ("game", "resources", "home", "snapshot", "seeds", "eula"):
        parser.add_argument("--" + name, type=Path)
    parser.add_argument("--press", type=int, nargs=4, metavar=("X", "Y", "Z", "COUNT"))
    parser.add_argument("--paired", action="store_true",
                        help="also place opposing press pairs with a common output (even COUNT)")
    parser.add_argument("--scarce", action="store_true",
                        help="compare press pairs competing for the last output slot (even COUNT)")
    parser.add_argument("--split", action="store_true",
                        help="compare loaded and unloaded pairs sharing an odd input stock (even COUNT)")
    parser.add_argument("--repeat", type=int, default=2, help="loaded runs per mode, alternating order")
    args = parser.parse_args()
    if not args.graph_only and (not all((args.game, args.resources, args.home, args.snapshot,
                                        args.seeds, args.eula, args.press)) or args.press[3] < 1):
        parser.error("server runs require all local inputs and --press with a positive count")
    if (args.paired or args.split or args.scarce) and (args.graph_only or args.press[3] % 2):
        parser.error("--paired, --scarce and --split require an even number of presses and server inputs")
    if args.repeat < 1:
        parser.error("positive --repeat required")
    args.output.mkdir(parents=True)
    data = {"complete": False, "graph_only": args.graph_only, "graph": {}, "loaded": {}}

    def save():
        (args.output / "summary.json").write_text(json.dumps(data, indent=2), encoding="utf8")

    for control in (False, True):
        data["graph"]["control" if control else "ice"] = graph(args.workshop, control, args.output)
        save()
    # Completion means all requested stages ran. A final balance can match
    # while intermediate world observations disagree with the graph.
    data["sampled_products_match_world"] = all(
        not any(result["mismatches"].values()) for result in data["graph"].values())
    save()
    if args.flow_tests:
        data["closed_fuel"] = closed_fuel(single_trace(
            args.flow_tests, args.output / "closed-fuel.txt", "compare_closed_fuel"))
        data["synthetic_transport"] = transport(args.flow_tests, args.output)
        data["synthetic_transport"]["server_free"] = server_transport(single_trace(
            args.flow_tests, args.output / "server-free.txt", "compare_server_transport"))
        save()
    if args.shared_tests:
        data["shared_press"] = shared_press(args.shared_tests, args.output)
        data["connected_transport"] = connected_transport(single_trace(
            args.shared_tests, args.output / "connected-transport.txt", "compare_connected_transport"))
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
        for family in ("split", "scarce"):
            if not getattr(args, family):
                continue
            args.press = [*press[:3], press[3] // 2]
            ref = family + "-control"
            control = live.run(args, args.output / ref, ref)
            projected = live.run(args, args.output / family, family)
            if live.split_signature(control) != live.split_signature(projected):
                raise RuntimeError(f"{family} diverged from loaded Create")
            data[family] = {"loaded": control["samples"], "offline": projected["samples"]}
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
