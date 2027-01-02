"""Run a versioned JSON scenario on a disposable native Test Lab server."""
import argparse
from pathlib import Path

import benchlock
from blueprint_lab import instance
from kubache_lab.scenario import execute, load
from kubache_lab.visual import write_report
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
        raise ValueError("output and new checkpoint must be outside the restored snapshot")
    report = run_case(config, out, spec, build=args.build, blueprints=args.blueprint,
                      restore=args.restore, checkpoint=args.checkpoint)
    if not report["passed"]:
        raise SystemExit(f"Scenario failed: {report.get('failure') or report.get('error')}")


def run_case(config, out, spec, *, build, blueprints=(), restore=None, checkpoint=None):
    """Run one isolated case. Keep server errors in the report for suite callers."""
    out.mkdir(parents=True, exist_ok=False)
    path = out / "report.json"
    report = dict(scenario=spec, build=build, passed=False, steps=[])
    try:
        with instance(config, out, "scenario", blueprints, restore=restore,
                      checkpoint=checkpoint, build=build) as world:
            execute(world, spec, report)
    except Exception as exc:
        report["passed"] = False
        report["error"] = f"{type(exc).__name__}: {exc}"
    finally:
        write_report(path, report)
        print(path)
    return report


if __name__ == "__main__":
    main()
