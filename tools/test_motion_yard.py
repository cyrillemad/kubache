"""Checks for the isolated MotionYard link and motion recorder."""
import math
import select
import socket
import time
from threading import Event

from motion_link import guest_link
from motion_measure import measurements


def test_guest_delay_order():
    with socket.socket() as host:
        host.bind(("127.0.0.1", 0))
        host.settimeout(5)
        host.listen()
        with guest_link(host.getsockname()[1], 50, 5) as port:
            with socket.create_connection(("127.0.0.1", port), timeout=5) as guest:
                server, _ = host.accept()
                with server:
                    server.settimeout(5)
                    start = time.monotonic()
                    data = bytes(range(256)) * 512
                    guest.sendall(data)
                    with server.makefile("rb") as reader:
                        assert reader.read(len(data)) == data
                    server.sendall(b"ok")
                    with guest.makefile("rb") as reader:
                        assert reader.read(2) == b"ok"
                    assert time.monotonic() - start >= 0.035


def test_guest_prediction_gate_keeps_downstream_open():
    upstream = Event()
    with socket.socket() as host:
        host.bind(("127.0.0.1", 0))
        host.settimeout(5)
        host.listen()
        with guest_link(host.getsockname()[1], 0, 0, upstream=upstream) as port:
            with socket.create_connection(("127.0.0.1", port), timeout=5) as guest:
                server, _ = host.accept()
                with server:
                    try:
                        guest.sendall(b"p")
                        server.sendall(b"s")
                        assert guest.recv(1) == b"s"
                        assert not select.select([server], [], [], .1)[0]
                    finally:
                        upstream.set()
                    server.settimeout(5)
                    assert server.recv(1) == b"p"


def test_camera_reversal_and_angle_wrap(tmp_path):
    rows = []

    def add(tick, x, z):
        rows.append(f"YARDPOSE {tick / 20} {tick} 0 {x} 89.9 {z} {x} 91 {z} 0 0")

    for i in range(40):
        add(i, 50 + i * 0.6, 1)
    add(43, 75.8, 1)
    for i in range(90):
        a = math.radians(min(i, 90-i)*9.6)
        add(44+i, 10.5+4*math.cos(a), 19.5+4*math.sin(a))
    log = tmp_path / "ctl.log"
    log.write_text("\n".join(rows))
    metrics, turns = measurements(log, 4)
    assert len(turns) == 89
    assert len(metrics["rail_gaps"]) == 1
    assert math.isclose(metrics["rail_gaps"][0]["ms"], 200)
    assert math.isclose(metrics["reversal_seconds"], 90 / 20)
    assert math.isclose(metrics["reversal_peak_interval_ms"], 50)
    assert math.isclose(metrics["reversal_peak_camera_step_blocks"], 8 * math.sin(math.radians(4.8)))
    assert metrics["rail_holds"] == metrics["rail_longest_hold_intervals"] == 0
    assert math.isclose(metrics["rail_p99_blocks_per_tick"], 0.6)
    assert metrics["reversal_max_excess_blocks"] < 0.02
    assert metrics["above_drive_plus_20pct"] == 0
    assert math.isclose(metrics["peak_deg_per_tick"], 9.6)


def test_body_drift_is_independent_of_camera_and_foot_drift(tmp_path):
    from motion_rider import measure

    lines = []
    for i in range(60):
        if i == 30:
            lines.append("YARDFILTER 0")
        x = 40 + min(i, 60 - i) * 0.3
        eye = x + 3
        shift = 0 if i < 30 else (i % 2) * 0.7
        lines.append(f"YARDPOSE {i / 50} {i} 0 {x} 90 0 {eye} 92 1 0 0")
        for own in (0, 1):
            center = x - eye + own * shift
            lines.append(f"YARDBODY {i / 50} {i} 0 {own} 1 2 -1 {x} 90 0 "
                         f"{x} 88 0 {center - .3} 0 0 {center + .3} 2 1")
    log = tmp_path / "ctl.log"
    log.write_text("\n".join(lines))
    report = measure(log)
    assert report["toggles"] == ["off"]
    assert not report["missing_model"]
    for row in report["rows"]:
        assert row["feet_x_range"] == 0
        expected = 0.7 if row["leg"] == "back" and row["model"] == "own" else 0
        assert math.isclose(row["body_x_range"], expected, abs_tol=1e-9)
