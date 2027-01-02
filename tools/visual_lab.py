"""Bundle one or more existing Test Lab reports in a standalone visual inspector."""
import argparse
import json
from pathlib import Path

from kubache_lab.visual import export_html


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("reports", type=Path, nargs="+")
    args = parser.parse_args()
    if args.out.suffix.lower() != ".html" or args.out.exists():
        parser.error("expected a new .html file")
    reports = []
    for path in args.reports:
        data = json.loads(path.read_text(encoding="utf-8-sig"))
        reports.append(dict(name=f"{path.parent.name} / {path.stem}", data=data))
    args.out.parent.mkdir(parents=True, exist_ok=True)
    export_html(args.out, reports)
    print(args.out.resolve())


if __name__ == "__main__":
    main()
