"""Declarative Test Lab steps. Only explicit operations can reach the game."""
import json
import math
import re

from .native import blueprint_name


def _pos(value, *, floating=False):
    return (isinstance(value, list) and len(value) == 3
            and all((type(n) is int and -(2**31) <= n < 2**31)
                    or (floating and type(n) is float and math.isfinite(n)) for n in value))


def _positions(value, limit=4096):
    return isinstance(value, list) and 1 <= len(value) <= limit and all(map(_pos, value))


def _path(path):
    return isinstance(path, str) and path.startswith("/") and not re.search(r"~(?![01])", path)


def _item(value):
    return isinstance(value, str) and re.fullmatch(r"[a-z0-9_:./-]+", value)


def _watch(rule):
    if not isinstance(rule, dict):
        return False
    kind = rule.get("kind")
    if kind == "inventory":
        return (rule.keys() == {"kind", "item", "at_least"} and _item(rule["item"])
                and type(rule["at_least"]) is int and 0 < rule["at_least"] < 2**32)
    keys = {"kind", "path", "value"} if kind == "equals" else {"kind", "path"}
    return kind in ("equals", "changed") and rule.keys() == keys and _path(rule["path"])


def _assertion(rule, positions):
    if not isinstance(rule, dict):
        return False
    if rule.get("kind") == "equals":
        return (rule.keys() == {"kind", "pos", "path", "value"} and _path(rule["path"])
                and _pos(rule["pos"]) and rule["pos"] in positions)
    if rule.get("kind") in ("item_total", "item_balance"):
        if rule["kind"] == "item_balance":
            items = rule.get("items")
            if (not isinstance(items, list) or not 1 <= len(items) <= 64
                    or not all(map(_item, items)) or len(set(items)) != len(items)):
                return False
            field = "items"
        else:
            if not _item(rule.get("item")):
                return False
            field = "item"
        return (rule.keys() == {"kind", "positions", field, "count"}
                and type(rule["count"]) is int and 0 <= rule["count"] < 2**64
                and _positions(rule["positions"], 64)
                and all(p in positions and rule["positions"].count(p) == 1 for p in rule["positions"]))
    return False


# Optional arguments have a trailing question mark. File paths never come from a step.
ARGS = {
    "set_block": "pos block", "fill": "start end block", "put": "pos slot item count?",
    "drop": "pos item count?", "step": "ticks", "inspect": "positions", "blocks": "positions",
    "timing": "pos", "items": "minimum maximum", "wait_until": "pos condition ticks",
    "timeline": "positions ticks assertions?", "capture_blueprint": "name origin size",
    "deploy_blueprint": "name origins",
}


def _validate_step(step):
    op = step.get("op")
    if not isinstance(op, str) or op not in ARGS:
        raise ValueError(f"unknown operation {op!r}")
    fields = ARGS[op].split()
    required = {key for key in fields if not key.endswith("?")}
    allowed = {key.rstrip("?") for key in fields} | {"id", "op", "expect"}
    if missing := required - step.keys():
        raise ValueError(f"missing arguments {sorted(missing)}")
    if extra := step.keys() - allowed:
        raise ValueError(f"unknown arguments {sorted(extra)}")
    for field in fields:
        key = field.rstrip("?")
        if key not in step:
            continue
        v = step[key]
        if key in ("start", "end", "pos", "minimum", "maximum", "origin", "size"):
            ok = _pos(v, floating=op in ("drop", "items")) and (key != "size" or min(v) > 0)
        elif key in ("positions", "origins"):
            ok = _positions(v)
            if op == "timeline":
                ok = ok and len(v) <= 64 and len(set(map(tuple, v))) == len(v)
        elif key in ("ticks", "count", "slot"):
            ok = type(v) is int and int(key != "slot") <= v <= dict(ticks=1_000_000, count=64, slot=65535)[key]
        elif key == "condition":
            ok = _watch(v)
        elif key == "assertions":
            ok = isinstance(v, list) and len(v) <= 64 and all(_assertion(r, step["positions"]) for r in v)
        elif key == "item":
            ok = _item(v)
        elif key == "block":
            ok = isinstance(v, str) and re.fullmatch(r"[a-z0-9_:./\[\]=,-]+", v)
        elif key == "name":
            ok = isinstance(v, str) and blueprint_name(v)
        else:
            raise ValueError(f"unsupported argument {key}")
        if not ok:
            raise ValueError(f"invalid {key}")
    if op == "items" and any(a >= b for a, b in zip(step["minimum"], step["maximum"])):
        raise ValueError("empty item area")
    if "expect" in step:
        expect = step["expect"]
        if not isinstance(expect, dict) or not expect or not all(p == "" or _path(p) for p in expect):
            raise ValueError("expect requires JSON Pointer keys")


def validate(spec):
    if (not isinstance(spec, dict) or spec.keys() != {"version", "steps"}
            or type(spec["version"]) is not int or spec["version"] != 1
            or not isinstance(spec["steps"], list) or not spec["steps"]):
        raise ValueError("expected version 1 and a nonempty steps array")
    seen = set()
    for index, step in enumerate(spec["steps"], 1):
        label = step.get("id") if isinstance(step, dict) else None
        if not isinstance(label, str) or not label.strip() or label in seen:
            raise ValueError(f"step {index}: missing or duplicate id")
        seen.add(label)
        try:
            _validate_step(step)
        except ValueError as exc:
            raise ValueError(f"step {index} ({label}): {exc}") from exc


def _unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key}")
        result[key] = value
    return result


def load(path):
    spec = json.loads(path.read_text(encoding="utf-8-sig"), object_pairs_hook=_unique)
    json.dumps(spec, allow_nan=False)
    validate(spec)
    return spec


def _expect(result, expectations):
    for path, expected in expectations.items():
        value = result
        # RFC 6901: the empty pointer selects the whole response, including [].
        for token in path[1:].split("/") if path else ():
            key = token.replace("~1", "/").replace("~0", "~")
            if isinstance(value, dict) and key in value:
                value = value[key]
            elif (isinstance(value, list) and re.fullmatch(r"0|[1-9][0-9]{0,9}", key)
                  and int(key) < len(value)):
                value = value[int(key)]
            else:
                return dict(path=path, expected=expected, missing=True)
        if json.dumps(value, sort_keys=True) != json.dumps(expected, sort_keys=True):
            return dict(path=path, expected=expected, actual=value)


def execute(world, spec, report):
    validate(spec)
    report.update(start_tick=world.tick, passed=False, steps=[])
    for step in spec["steps"]:
        op = step["op"]
        args = {k: v for k, v in step.items() if k not in ("id", "op", "expect")}
        entry = dict(id=step["id"], op=op, start_tick=world.tick)
        report["steps"].append(entry)
        try:
            result = getattr(world, op)(**args)
            if op in ("set_block", "put", "drop", "fill"):
                world.flush()
            if op == "step":
                result = dict(mspt=result)
            entry["result"] = result
            if op == "timeline" and result["timeline"]["failure"] is not None:
                failure = result["timeline"]["failure"]
            elif op == "wait_until" and not result["matched"]:
                failure = dict(reason="timeout", row=result["row"])
            else:
                failure = _expect(result, step.get("expect", {}))
            if failure is not None:
                report["failure"] = dict(step=step["id"], tick=world.tick, detail=failure)
                return
        except Exception as exc:
            report["failure"] = dict(step=step["id"], last_known_tick=world.tick, error=str(exc))
            raise
        finally:
            entry["end_tick"] = report["end_tick"] = world.tick
    report["passed"] = True
