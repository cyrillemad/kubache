"""The bench lock: one line per machine, measures alone, shared jobs side by side, old clients still served.

Run: python -I -m pytest tools/test_benchlock.py -q   (or without pytest: python -I tools/test_benchlock.py)
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "benchlock.py"

# The locked command: note when it started and ended, holding the lock for a while in between.
HOLD = """
import json, sys, time
start = time.time()
time.sleep(float(sys.argv[2]))
with open(sys.argv[1], "w") as f:
    json.dump({"start": start, "end": time.time()}, f)
"""


def _env(lock_dir):
    env = {k: v for k, v in os.environ.items() if k != "KUBACHE_BENCHLOCK"}
    env["KUBACHE_BENCHLOCK_DIR"] = str(lock_dir)
    return env


class BenchLockTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="benchlock-test-"))

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_two_checkouts_share_one_lock(self):
        lock_dir = self.tmp / "lock"
        hold = self.tmp / "hold.py"
        hold.write_text(HOLD, encoding="utf-8")
        procs, outs = [], []
        for name in ("checkout-a", "checkout-b"):
            tools = self.tmp / name / "tools"  # a different ROOT for each copy of the script
            tools.mkdir(parents=True)
            shutil.copy(SCRIPT, tools / "benchlock.py")
            out = self.tmp / f"{name}.json"
            outs.append(out)
            procs.append(subprocess.Popen(
                [sys.executable, "-I", str(tools / "benchlock.py"), "run", "--label", name, "--",
                 sys.executable, "-I", str(hold), str(out), "2"],
                env=_env(lock_dir), stdout=subprocess.PIPE, stderr=subprocess.STDOUT))
        for p in procs:
            log = p.communicate(timeout=120)[0].decode(errors="replace")
            self.assertEqual(p.returncode, 0, log)
        a, b = sorted((json.loads(o.read_text()) for o in outs), key=lambda r: r["start"])
        self.assertLessEqual(a["end"], b["start"], f"the two benches overlapped: {a} {b}")

    def test_default_lock_is_outside_the_checkout(self):
        env = {k: v for k, v in os.environ.items() if k != "KUBACHE_BENCHLOCK_DIR"}
        code = "import benchlock; print(benchlock.DIR); print(benchlock.ROOT)"
        out = subprocess.run([sys.executable, "-c", code], cwd=HERE, env=env, check=True,
                             capture_output=True, text=True).stdout.split("\n")
        lock_dir, root = Path(out[0]), Path(out[1])
        if os.name == "nt":
            want = Path(os.environ["LOCALAPPDATA"]) / "kubache" / "benchlock"
        else:
            want = Path.home() / ".cache" / "kubache" / "benchlock"
        self.assertEqual(lock_dir, want)
        self.assertFalse(lock_dir.is_relative_to(root), lock_dir)


class Jobs:
    """Helpers: start locked jobs that record when they ran, and collect those times."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="benchlock-conc-"))
        self.hold = self.tmp / "hold.py"
        self.hold.write_text(HOLD, encoding="utf-8")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    # -- helpers ----------------------------------------------------------

    def start(self, name, secs, mode="measure", game=False, slots=3, extra_env=None):
        out = self.tmp / f"{name}.json"
        env = _env(self.tmp / "lock")
        env["KUBACHE_BENCHLOCK_SLOTS"] = str(slots)
        if extra_env:
            env.update(extra_env)
        cmd = [sys.executable, "-I", str(SCRIPT), "run", "--mode", mode]
        if game:
            cmd.append("--game")
        cmd += ["--label", name, "--poll", "0.1", "--",
                sys.executable, "-I", str(self.hold), str(out), str(secs)]
        proc = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return proc, out

    def finish(self, jobs):
        """jobs: dict name -> (proc, out_path). Returns {name: {"start", "end"}}."""
        times = {}
        for name, (proc, out) in jobs.items():
            log = proc.communicate(timeout=120)[0].decode(errors="replace")
            self.assertEqual(proc.returncode, 0, f"{name} failed:\n{log}")
            times[name] = json.loads(out.read_text())
        return times

    def status(self, slots=3):
        r = subprocess.run([sys.executable, "-I", str(SCRIPT), "status"],
                           env=_env(self.tmp / "lock") | {"KUBACHE_BENCHLOCK_SLOTS": str(slots)},
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        return json.loads(r.stdout)



class ConcurrencyTest(Jobs, unittest.TestCase):

    def test_shared_jobs_run_together(self):
        jobs = {n: self.start(n, 2, mode="shared") for n in ("a", "b", "c")}
        t = self.finish(jobs)
        earliest_end = min(v["end"] for v in t.values())
        for name, v in t.items():
            self.assertLess(v["start"], earliest_end, f"{name} did not run with the others: {t}")

    def test_shared_jobs_respect_the_slot_count(self):
        jobs = {n: self.start(n, 1.5, mode="shared", slots=2) for n in ("a", "b", "c")}
        t = self.finish(jobs)
        points = sorted({v[k] for v in t.values() for k in ("start", "end")})
        for p in points:
            open_now = sum(1 for v in t.values() if v["start"] <= p < v["end"])
            self.assertLessEqual(open_now, 2, f"more than 2 jobs open at t={p}: {t}")

    def test_measure_waits_for_running_shared_and_blocks_newer_shared(self):
        a, a_out = self.start("A", 3, mode="shared")
        time.sleep(0.7)
        m, m_out = self.start("M", 1, mode="measure")
        time.sleep(0.7)
        b, b_out = self.start("B", 1, mode="shared")
        t = self.finish({"A": (a, a_out), "M": (m, m_out), "B": (b, b_out)})
        self.assertGreaterEqual(t["M"]["start"], t["A"]["end"], t)
        self.assertGreaterEqual(t["B"]["start"], t["M"]["end"], t)

    def test_two_game_jobs_do_not_overlap_but_a_build_runs_beside(self):
        g1, g1_out = self.start("G1", 2, mode="shared", game=True)
        time.sleep(0.7)
        g2, g2_out = self.start("G2", 1, mode="shared", game=True)
        c, c_out = self.start("C", 1, mode="shared")
        t = self.finish({"G1": (g1, g1_out), "G2": (g2, g2_out), "C": (c, c_out)})
        self.assertGreaterEqual(t["G2"]["start"], t["G1"]["end"], t)
        self.assertLess(t["C"]["start"], t["G1"]["end"], t)

    def test_a_killed_holder_frees_its_slot(self):
        a, _ = self.start("A", 10, mode="shared", slots=1)  # its command outlives it, the lock does not
        time.sleep(1.0)
        b = self.start("B", 0.5, mode="shared", slots=1)
        time.sleep(1.0)
        a.kill()  # the holder dies; its OS lock on the ticket goes with it
        killed = time.time()
        a.communicate()
        t = self.finish({"B": b})
        self.assertLess(t["B"]["start"] - killed, 5, t)

    def test_status_shows_mode(self):
        proc, out = self.start("S", 3, mode="shared", game=True)
        deadline = time.time() + 10
        while True:
            st = self.status()
            rec = next((r for r in st["running"] if r["label"] == "S"), None)
            if rec is not None or time.time() > deadline:
                break
            time.sleep(0.1)
        self.assertIsNotNone(rec, f"S never showed up as running: {st}")
        self.assertEqual(rec["mode"], "shared")
        self.assertIs(rec["game"], True)
        self.assertEqual(st["slots"], 3)
        self.finish({"S": (proc, out)})

    def test_measure_inside_a_shared_parent_does_not_wait_for_its_parent(self):
        a, a_out = self.start("A", 3, mode="shared")
        time.sleep(0.7)
        child_out = self.tmp / "child.json"
        parent = subprocess.Popen(
            [sys.executable, "-I", str(SCRIPT), "run", "--mode", "shared",
             "--label", "P", "--poll", "0.1", "--",
             sys.executable, "-I", str(SCRIPT), "run", "--mode", "measure",
             "--label", "child", "--poll", "0.1", "--",
             sys.executable, "-I", str(self.hold), str(child_out), "1"],
            env=_env(self.tmp / "lock") | {"KUBACHE_BENCHLOCK_SLOTS": "3"},
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        log = parent.communicate(timeout=60)[0].decode(errors="replace")
        self.assertEqual(parent.returncode, 0, f"parent deadlocked:\n{log}")
        t = self.finish({"A": (a, a_out)})
        child = json.loads(child_out.read_text())
        self.assertGreaterEqual(child["start"], t["A"]["end"], {"A": t["A"], "child": child})


# The client every worktree branched before the two modes still runs (commit 52036df): one exclusive line.
LEGACY_COMMIT = "52036df"


class LegacyClientTest(Jobs, unittest.TestCase):
    """Old clients keep queueing while the new ones run: each side waits for the other, nobody starves."""

    def setUp(self):
        super().setUp()
        r = subprocess.run(["git", "-C", str(HERE), "show", f"{LEGACY_COMMIT}:tools/benchlock.py"],
                           capture_output=True)
        if r.returncode:
            self.skipTest(f"no {LEGACY_COMMIT} in this repository")
        tools = self.tmp / "old" / "tools"
        tools.mkdir(parents=True)
        self.legacy = tools / "benchlock.py"
        self.legacy.write_bytes(r.stdout)

    def start_legacy(self, name, secs):
        out = self.tmp / f"{name}.json"
        proc = subprocess.Popen(
            [sys.executable, "-I", str(self.legacy), "run", "--label", name, "--",
             sys.executable, "-I", str(self.hold), str(out), str(secs)],
            env=_env(self.tmp / "lock"), stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return proc, out

    def test_new_shared_job_waits_for_a_running_legacy_one(self):
        old = self.start_legacy("L", 2)
        time.sleep(0.7)
        new = self.start("S", 1, mode="shared")
        t = self.finish({"L": old, "S": new})
        self.assertGreaterEqual(t["S"]["start"], t["L"]["end"], t)

    def test_legacy_job_waits_for_running_shared_ones(self):
        a = self.start("A", 2, mode="shared")
        b = self.start("B", 2, mode="shared")
        time.sleep(0.7)
        old = self.start_legacy("L", 1)
        t = self.finish({"A": a, "B": b, "L": old})
        self.assertGreaterEqual(t["L"]["start"], max(t["A"]["end"], t["B"]["end"]), t)

    def test_waiting_legacy_job_holds_back_newer_shared_ones(self):
        a = self.start("A", 2, mode="shared")
        time.sleep(0.7)
        old = self.start_legacy("L", 1)
        time.sleep(0.7)
        b = self.start("B", 1, mode="shared")
        t = self.finish({"A": a, "L": old, "B": b})
        self.assertGreaterEqual(t["L"]["start"], t["A"]["end"], t)
        self.assertGreaterEqual(t["B"]["start"], t["L"]["end"], t)


if __name__ == "__main__":
    unittest.main()
