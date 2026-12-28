"""Offline one-line intake for Kubache Create playtests."""

import argparse
import json
import re
import sys
from collections import defaultdict
from datetime import UTC, datetime
from pathlib import Path
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs" / "create-port"
LOG = ROOT / ".local" / "create-triage" / "events.jsonl"


def cases():
    backlog = DOCS / "BACKLOG.md"
    if not backlog.is_file():
        return {"INBOX"}
    body = backlog.read_text(encoding="utf-8-sig")
    return set(re.findall(r"^(?:\| |## )([A-Z]+-\d+) ", body, re.MULTILINE)) | {"INBOX"}


def notes():
    seed = DOCS / "OBSERVATIONS.md"
    body = seed.read_text(encoding="utf-8-sig") if seed.is_file() else ""
    rows = re.findall(r"^\| (\w+) \| ([A-Z]+-\d+) \| (.+) \|$", body, re.MULTILINE)
    data = {key: (case, line) for key, case, line in rows}
    if (body.strip() and not rows) or len(data) != len(rows) or {c for c, _ in data.values()} - cases():
        raise ValueError("Проверьте ID и задачи в OBSERVATIONS.md")
    if LOG.exists():
        with LOG.open(encoding="utf-8") as file:
            for n, line in enumerate(file, 1):
                try:
                    event = json.loads(line)
                    if "text" in event:
                        key = event["id"]
                        if key in data:
                            raise ValueError("повтор ID")
                        data[key] = ("INBOX", event["text"])
                    else:
                        for key in event["ids"]:
                            data[key] = (event["case"], data[key][1])
                except (KeyError, ValueError, TypeError) as error:
                    raise ValueError(f"{LOG}, строка {n}: {error}") from error
    return data


def append(**event):
    event["utc"] = datetime.now(UTC).isoformat()
    LOG.parent.mkdir(parents=True, exist_ok=True)
    with LOG.open("a", encoding="utf-8") as file:
        file.write(json.dumps(event, ensure_ascii=False) + "\n")


def add(line):
    line = line.strip()
    if not line.lstrip("!").strip():
        raise ValueError("Нужен текст наблюдения")
    key = uuid4().hex[:12]
    append(id=key, text=line)
    print(f"+ {key}")
    if line.startswith("!"):
        print("Риск для мира. Остановите опасный опыт и сохраните копию для разбора.")
    return key


def link(case, ids):
    if case not in cases():
        raise ValueError(f"Нет задачи {case} в BACKLOG.md")
    missing = set(ids) - notes().keys()
    if missing:
        raise ValueError("Нет записей " + ", ".join(sorted(missing)))
    append(case=case, ids=ids)
    print(f"{case} ← {', '.join(ids)}")


def report():
    data = notes()
    groups = defaultdict(lambda: defaultdict(list))
    for key, (case, line) in data.items():
        groups[case][line].append(key)
    new = sum(case == "INBOX" for case, _ in data.values())
    print(
        f"Записей {len(data)} · без привязки {new} · задач {len(groups.keys() - {'INBOX'})}"
    )
    for case in sorted(groups, key=lambda c: (c != "INBOX", c)):
        print(f"\n{case}")
        for line, keys in sorted(
            groups[case].items(), key=lambda p: not p[0].startswith("!")
        ):
            print(f"  ×{len(keys)} {line}  [{', '.join(keys)}]")


def play():
    print("Одна фраза и Enter. ! в начале для риска потери, дюпа или падения.")
    print("/list — сводка, /q — выход. Записи остаются на этом ПК.")
    while True:
        try:
            line = input("> ").strip()
        except (EOFError, KeyboardInterrupt):
            return
        if line == "/q":
            return
        if line == "/list":
            report()
        elif line.lstrip("!").strip():
            add(line)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action")
    sub.add_parser("report")
    sub.add_parser("play")
    sub.add_parser("add").add_argument("text")
    cmd = sub.add_parser("link")
    cmd.add_argument("case", type=str.upper)
    cmd.add_argument("ids", nargs="+")
    args = parser.parse_args()
    try:
        if args.action == "play":
            play()
        elif args.action == "add":
            add(args.text)
        elif args.action == "link":
            link(args.case, args.ids)
        else:
            report()
    except (ValueError, OSError) as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main()
