"""Compare only observations made by Test Lab, in their original tick order."""


def difference(a, b, path=""):
    """First differing JSON pointer, distinguishing a missing field from null."""
    if type(a) is type(b):
        if isinstance(a, dict):
            for key in sorted(a.keys() | b.keys()):
                sub = path + "/" + key.replace("~", "~0").replace("/", "~1")
                if key not in a or key not in b:
                    return dict(path=sub, a=a.get(key), b=b.get(key), missing="a" if key not in a else "b")
                if mismatch := difference(a[key], b[key], sub):
                    return mismatch
            return None
        if isinstance(a, list):
            for i, (left, right) in enumerate(zip(a, b)):
                if mismatch := difference(left, right, f"{path}/{i}"):
                    return mismatch
            if len(a) != len(b):
                return dict(path=path, a=len(a), b=len(b), reason="length")
            return None
        if a == b:
            return None
    return dict(path=path, a=a, b=b)


def observations(step):
    result = step["result"]
    if step["op"] == "step":
        return None  # wall-clock mspt only
    if step["op"] in ("timeline", "wait_until"):
        return {k: v for k, v in result.items() if k not in ("elapsed_ns", "metrics", "mod_tickets")}
    return result


def compare(a, b):
    """A failed reference never certifies the candidate, even on identical failures."""
    if a["scenario"] != b["scenario"]:
        raise ValueError("scenarios differ")
    if "error" in a or "error" in b:
        return dict(status="error", errors={r["build"]: r["error"] for r in (a, b) if "error" in r})
    if not a["passed"]:
        return dict(status="baseline_failed", failure=a["failure"])
    if not b["passed"]:
        return dict(status="candidate_failed", failure=b["failure"])
    commands = a["scenario"]["steps"]
    for report in (a, b):
        if [s["id"] for s in report["steps"]] != [s["id"] for s in commands]:
            raise ValueError("incomplete scenario report")
    for left, right in zip(a["steps"], b["steps"]):
        step = left["id"]
        start = left["start_tick"]
        if start != right["start_tick"]:
            return dict(status="different", step=step, tick=min(start, right["start_tick"]),
                        diff=dict(path="/start_tick", a=start, b=right["start_tick"]))
        x, y = observations(left), observations(right)
        if left["op"] == "timeline":
            # Compare chronologically, including an event missing on just one side.
            xs, ys = (r["timeline"]["events"] for r in (x, y))
            for i in range(max(len(xs), len(ys))):
                first = xs[i] if i < len(xs) else None
                second = ys[i] if i < len(ys) else None
                tick = min(e["tick"] for e in (first, second) if e is not None)
                if not first or not second or first["tick"] != second["tick"]:
                    diff = dict(path=f"/timeline/events/{i}/tick", a=first and first["tick"],
                                b=second and second["tick"])
                else:
                    diff = difference(first["rows"], second["rows"], f"/timeline/events/{i}/rows")
                if diff:
                    return dict(status="different", step=step, tick=tick, diff=diff)
            x, y = x["timeline"]["failure"], y["timeline"]["failure"]
        end = min(left["end_tick"], right["end_tick"])
        diff = difference(left["end_tick"], right["end_tick"], "/end_tick") or difference(x, y)
        if diff:
            return dict(status="different", step=step, tick=end, diff=diff)
    return dict(status="passed")
