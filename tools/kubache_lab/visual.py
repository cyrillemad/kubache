"""Build an offline inspector. Reports are data, never executable markup."""
import json
from pathlib import Path


def export_html(path, reports, *, suite=None):
    root = Path(__file__).parent
    template = (root / "inspector.html").read_text(encoding="utf8")
    script = (root / "inspector.js").read_text(encoding="utf8")
    payload = json.dumps(reports, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
    # Stop even a report containing an HTML closing script tag from leaving its data element.
    html = template.replace("/* SCRIPT */", script).replace("/* REPORTS */", payload.replace("<", "\\u003c"))
    if suite is not None:
        data = json.dumps(suite, ensure_ascii=False, allow_nan=False).replace("<", "\\u003c")
        html = html.replace("<main>", '<main><script type="application/json" id="suite">' + data + '</script>', 1)
    path.write_text(html, encoding="utf8")


def write_report(path, result):
    path.write_text(json.dumps(result, indent=2, ensure_ascii=False), encoding="utf8")
    export_html(path.with_name("inspector.html"), [dict(name=path.parent.name, data=result)])
