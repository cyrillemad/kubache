"""Run a versioned JSON scenario on a disposable native Test Lab server."""
import argparse
import json
from pathlib import Path

import benchlock
from blueprint_lab import instance
from kubache_lab.scenario import execute, load
from run_lab import load_config


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", nargs="?", type=Path)
    parser.add_argument("out", nargs="?", type=Path)
    parser.add_argument("--scenario", required=True, type=Path)
    parser.add_argument("--validate", action="store_true")
    parser.add_argument("--build", choices=["a", "b"], default="a")
    parser.add_argument("--restore", type=Path)
    parser.add_argument("--checkpoint", type=Path)
    parser.add_argument("--blueprint", action="append", type=Path, default=[])
    args = parser.parse_args()
    try:
        spec = load(args.scenario)
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    if args.validate:
        print(f"Valid scenario: {len(spec['steps'])} steps")
        return
    if not args.config or not args.out:
        parser.error("config and out are required to run a scenario")
    benchlock.run_locked(lambda: run(args, spec), "scenario-lab")


def run(args, spec):
    config = load_config(args.config, restoring=args.restore is not None)
    out = args.out.resolve()
    if args.restore and (out.is_relative_to(args.restore.resolve())
                         or (args.checkpoint and args.checkpoint.resolve().is_relative_to(args.restore.resolve()))):
        parser.error("output and new checkpoint must be outside the restored snapshot")
    out.mkdir(parents=True, exist_ok=False)
    path = out / "report.json"
    report = dict(scenario=spec, build=args.build, passed=False)
    try:
        with instance(config, out, "scenario", args.blueprint, restore=args.restore,
                      checkpoint=args.checkpoint, build=args.build) as world:
            execute(world, spec, report)
    except Exception as exc:
        report["passed"] = False
        report["error"] = str(exc)
        raise
    finally:
        path.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf8")
        print(path)
    if not report["passed"]:
        raise SystemExit(f"Scenario failed: {report['failure']}")


if __name__ == "__main__":
    main()
