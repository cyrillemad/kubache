"""Run Test Lab scenarios on a reference (A) and a candidate (B)."""
import argparse
import hashlib
import json
from pathlib import Path

import benchlock
from kubache_lab.regression import compare
from kubache_lab.scenario import load
from kubache_lab.visual import export_html
from run_lab import load_config
from scenario_lab import run_case


EXAMPLES = Path(__file__).parent / "scenarios"


def plan(paths, restore):
    if paths:
        jobs = [(path, restore) for path in paths]
    else:
        jobs = [(EXAMPLES / name, None) for name in
                ("hopper.json", "fan-drive.json", "tanks.json", "flour-wash.json")]
        if restore:
            jobs.append((EXAMPLES / "resume-hopper.json", restore))
    return [(path.stem, load(path), source) for path, source in jobs]


def fingerprint(path):
    with path.open("rb") as stream:
        return dict(file=path.name, sha256=hashlib.file_digest(stream, "sha256").hexdigest())


def publish(out, summary, reports):
    (out / "suite.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False), encoding="utf8")
    export_html(out / "index.html", reports, suite=summary)


def run(config, out, jobs, blueprints):
    builds = {key: fingerprint(getattr(config, key)) for key in ("a", "b")}
    summary = dict(builds=builds, total=len(jobs), cases=[], passed=False)
    reports = []
    out.mkdir(parents=True, exist_ok=False)
    for index, (name, spec, source) in enumerate(jobs, 1):
        folder = out / f"{index:02d}"
        pair = {}
        for key in ("a", "b"):
            pair[key] = run_case(config, folder / key, spec, build=key,
                                 restore=source, blueprints=blueprints)
            reports.append(dict(name=f"{index:02d} · {name} / {key.upper()}", data=pair[key]))
        case = dict(name=name, source="checkpoint" if source else "fresh", **compare(pair["a"], pair["b"]))
        case["reports"] = {key: f"{index:02d}/{key}/report.json" for key in pair}
        summary["cases"].append(case)
        print(f"{index}/{len(jobs)} {name}: {case['status']}", flush=True)
        summary["passed"] = index == len(jobs) and all(c["status"] == "passed" for c in summary["cases"])
        publish(out, summary, reports)
    print(out / "index.html")
    if not summary["passed"]:
        raise SystemExit(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--scenario", action="append", type=Path, help="replace defaults, repeatable")
    parser.add_argument("--restore", type=Path, help="add the hopper restore case or restore all explicit scenarios")
    parser.add_argument("--blueprint", action="append", type=Path, default=[])
    args = parser.parse_args()
    out = args.out.resolve()
    if args.restore and out.is_relative_to(args.restore.resolve()):
        parser.error("output must be outside the checkpoint")
    jobs = plan(args.scenario, args.restore)
    config = load_config(args.config, restoring=all(source for _, _, source in jobs))
    benchlock.run_locked(lambda: run(config, out, jobs, args.blueprint), "regression-lab")


if __name__ == "__main__":
    main()
