"""Run with python -B -m unittest discover -s tools -p test_kubache_lab.py."""
import gzip
from copy import deepcopy
import io
import json
import queue
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, call, patch

import regression_lab

from kubache_lab import fan_wash, regression, scenario, snapshots
from kubache_lab.visual import write_report
from kubache_lab.server import World
from kubache_lab.native import BLUEPRINTS, NativeWorld, PREFIX, stage_blueprints
from run_lab import compare


def world_with(*lines):
    output = queue.Queue()
    for line in lines:
        output.put("System chat: " + line)
    output.put(None)
    return World(SimpleNamespace(stdin=io.StringIO()), output)


class RegressionTests(unittest.TestCase):
    def setUp(self):
        trace = dict(events=[
            dict(tick=10, rows=[dict(pos=[1, 2, 3], amount=3)]),
            dict(tick=12, rows=[dict(pos=[1, 2, 3], amount=2)]),
            dict(tick=14, rows=[dict(pos=[1, 2, 3], amount=1)]),
        ], failure=None)
        result = dict(timeline=trace, metrics=dict(checks=5), elapsed_ns=810)
        self.a = dict(build="a", passed=True, scenario=dict(steps=[dict(id="balance")]),
                      steps=[dict(id="balance", op="timeline", start_tick=10, end_tick=15, result=result)])
        self.b = deepcopy(self.a)
        self.b["build"] = "b"
        self.result = self.b["steps"][0]["result"]

    def test_service_counters_ignored_but_transient_change_detected(self):
        self.result.update(metrics=dict(checks=900), elapsed_ns=5000)
        self.assertEqual(regression.compare(self.a, self.b)["status"], "passed")
        self.result["timeline"]["events"][1]["rows"][0]["amount"] = 4
        comparison = regression.compare(self.a, self.b)
        self.assertEqual((comparison["step"], comparison["tick"]), ("balance", 12))
        self.assertEqual(comparison["diff"], dict(path="/timeline/events/1/rows/0/amount", a=2, b=4))

    def test_missing_event_and_drift(self):
        events = self.result["timeline"]["events"]
        events[1]["tick"] = 13
        self.assertEqual(regression.compare(self.a, self.b)["tick"], 12)
        events.pop(1)
        self.assertEqual(regression.compare(self.a, self.b)["tick"], 12)

    def test_matching_failures_are_not_success(self):
        self.b.update(passed=False, failure=dict(step="balance", tick=12))
        self.assertEqual(regression.compare(self.a, self.b)["status"], "candidate_failed")
        self.a.update(passed=False, failure=self.b["failure"])
        self.assertEqual(regression.compare(self.a, self.b)["status"], "baseline_failed")
        self.b.update(error="server failed")
        self.assertEqual(regression.compare(self.a, self.b)["status"], "error")

    def test_missing_field_is_not_null_and_bool_is_not_number(self):
        self.assertEqual(regression.difference({}, {"value": None})["missing"], "a")
        self.assertIsNotNone(regression.difference(False, 0))
        self.assertIsNone(regression.difference({"a": 1, "b": 2}, {"b": 2, "a": 1}))

    def test_suite_continues_after_difference_and_returns_failure(self):
        bad = deepcopy(self.b)
        bad["steps"][0]["result"]["timeline"]["events"][1]["rows"][0]["amount"] = 4
        with TemporaryDirectory() as tmp:
            out = Path(tmp) / "reports"
            config = SimpleNamespace(a=Path(__file__), b=Path(__file__))
            jobs = [(name, self.a["scenario"], None) for name in ("first", "second")]
            with patch.object(regression_lab, "run_case", side_effect=[self.a, bad, self.a, self.b]), \
                    patch("builtins.print"), self.assertRaises(SystemExit) as raised:
                regression_lab.run(config, out, jobs, [])
            self.assertEqual(raised.exception.code, 1)
            summary = json.loads((out / "suite.json").read_text(encoding="utf8"))
            self.assertFalse(summary["passed"])
            self.assertEqual([c["status"] for c in summary["cases"]], ["different", "passed"])
            self.assertEqual(summary["cases"][0]["tick"], 12)
            self.assertIn('id="suite"', (out / "index.html").read_text(encoding="utf8"))

    def test_defaults_only_restore_the_resume_case(self):
        jobs = regression_lab.plan([], Path("saved"))
        self.assertEqual([source for _, _, source in jobs], [None, None, None, None, Path("saved")])
        self.assertEqual(jobs[-1][0], "resume-hopper")


class VisualTests(unittest.TestCase):
    def test_offline_report_preserves_data_and_escapes_html(self):
        result = dict(steps=[], passed=False, error="Ошибка </script><script>bad()</script>")
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "report.json"
            write_report(path, result)
            self.assertEqual(json.loads(path.read_text(encoding="utf8")), result)
            html = path.with_name("inspector.html").read_text(encoding="utf8")
            self.assertNotIn("<script>bad()", html)
            self.assertNotIn("<script src=", html)
            payload = html.split('id="data">', 1)[1].split("</script>", 1)[0]
            self.assertEqual(json.loads(payload)[0]["data"], result)


class ScenarioTests(unittest.TestCase):
    def test_examples_validate(self):
        for name in ("hopper", "resume-hopper", "fan-drive", "tanks", "flour-wash"):
            with self.subTest(name=name):
                scenario.load(Path(__file__).parent / "scenarios" / (name + ".json"))

    def test_balance_requires_distinct_cells_and_items(self):
        path = Path(__file__).parent / "scenarios/flour-wash.json"
        for field, value in (("items", []), ("items", ["x", "x"]), ("count", -1),
                             ("positions", [[0, 0, 0]]), ("positions", [[133, 180, -351]] * 2)):
            spec = scenario.load(path)
            step = next(s for s in spec["steps"] if s["id"] == "wash")
            step["assertions"][0][field] = value
            with self.subTest(field=field, value=value), self.assertRaisesRegex(ValueError, "wash"):
                scenario.validate(spec)

    def test_empty_pointer_checks_all_drops(self):
        step = dict(id="remaining", op="items", minimum=[0, 0, 0], maximum=[1, 1, 1], expect={"": []})
        for stacks in ([], [dict(item="create:dough", count=1)]):
            world = Mock(tick=24)
            world.items.return_value = stacks
            report = {}
            scenario.execute(world, dict(version=1, steps=[step]), report)
            self.assertEqual(report["passed"], not stacks)

    def test_validation_precedes_all_edits(self):
        edit = dict(id="place", op="set_block", pos=[1, 2, 3], block="minecraft:stone")
        for invalid in (
            edit, dict(id="x", op="_request"), dict(id="x", op="step", ticks=True),
            dict(id="x", op="step", ticks=1, typo=True),
            dict(id="x", op="timeline", ticks=1, positions=[[1, 2, 3]],
                 assertions=[dict(kind="item_total", positions=[[1, 2, 4]], item="stone", count=3)]),
            dict(id="x", op="capture_blueprint", name="foo", size=[1, 1, 1], origin=[1, 2, 3],
                 library="outside"),
        ):
            world = Mock()
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                scenario.execute(world, dict(version=1, steps=[edit, invalid]), {})
            world.set_block.assert_not_called()

    def test_wait_timeout_and_assertion_stop_before_next_step(self):
        pos = [1, 2, 3]
        for step, result in (
            (dict(op="wait_until", pos=pos, ticks=3, condition=dict(kind="changed", path="/block")),
             dict(matched=False, row=dict(pos=pos))),
            (dict(op="timeline", ticks=3, positions=[pos]), dict(timeline=dict(failure=dict(tick=14)))),
        ):
            world = Mock(tick=11)

            def advance(**args):
                world.tick = 14
                return result

            getattr(world, step["op"]).side_effect = advance
            report = {}
            steps = [dict(step, id="watch"), dict(op="step", id="later", ticks=1)]
            scenario.execute(world, dict(version=1, steps=steps), report)
            self.assertFalse(report["passed"])
            self.assertEqual(report["failure"]["tick"], 14)
            self.assertEqual(report["steps"][0]["result"], result)
            world.step.assert_not_called()

    def test_expect_distinguishes_absent_null_and_false(self):
        world = Mock(tick=15)
        world.inspect.return_value = [{"a/b": {"~": None}, "value": False}]
        for path, value, passed in (("/0/a~1b/~0", None, True), ("/0/missing", None, False),
                                    ("/0/value", 0, False), ("/0/value", False, True)):
            step = dict(id="read", op="inspect", positions=[[1, 2, 3]], expect={path: value})
            report = {}
            scenario.execute(world, dict(version=1, steps=[step]), report)
            self.assertEqual(report["passed"], passed)

    def test_edit_error_belongs_to_its_own_step(self):
        world = Mock(tick=42)
        world.flush.side_effect = RuntimeError("edit rejected")
        step = dict(id="supply", op="put", pos=[1, 2, 3], slot=0, item="minecraft:stone")
        report = {}
        with self.assertRaisesRegex(RuntimeError, "edit rejected"):
            scenario.execute(world, dict(version=1, steps=[step]), report)
        self.assertEqual(report["failure"]["step"], "supply")
        self.assertEqual(report["end_tick"], 42)


class SnapshotTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.instance = self.root / "source"
        self.checkpoint = self.root / "save"
        world = self.instance / "world"
        world.mkdir(parents=True)
        (world / "session.lock").write_bytes(b"unused")
        (world / "fixture").write_bytes(b"original")
        (self.instance / "server.properties").write_bytes(b"never copy")
        mod = self.instance / "sunrise-mod-data/create"
        mod.mkdir(parents=True)
        (mod / "state").write_bytes(b"oil")
        with gzip.open(world / "level.dat", "wb") as level:
            level.write(bytes.fromhex("0a0000 0a000444617461 04000454696d65 000000000000002a 0000"))

    def test_restore_copies_world_and_mod_data_independently(self):
        snapshots.capture(self.instance, self.checkpoint, 42)
        a, b = self.root / "a", self.root / "b"
        self.assertEqual(snapshots.restore(self.checkpoint, a), 42)
        (a / "world/fixture").write_bytes(b"changed")
        (a / "sunrise-mod-data/create/state").write_bytes(b"empty")
        self.assertEqual(snapshots.restore(self.checkpoint, b), 42)
        self.assertEqual((b / "world/fixture").read_bytes(), b"original")
        self.assertEqual((b / "sunrise-mod-data/create/state").read_bytes(), b"oil")
        self.assertFalse((b / "world/session.lock").exists())
        self.assertFalse((b / "server.properties").exists())
        with self.assertRaises(FileExistsError):
            snapshots.restore(self.checkpoint, a)

    def test_rejects_wrong_tick_overwrite_and_changed_file(self):
        with self.assertRaisesRegex(ValueError, "saved tick"):
            snapshots.capture(self.instance, self.checkpoint, 41)
        self.assertFalse(self.checkpoint.exists())
        snapshots.capture(self.instance, self.checkpoint, 42)
        with self.assertRaises(ValueError):
            snapshots.capture(self.instance, self.checkpoint, 42)
        with self.assertRaises(ValueError):
            snapshots.restore(self.checkpoint, self.checkpoint / "new")
        (self.checkpoint / "world/fixture").write_bytes(b"tampered")
        with self.assertRaisesRegex(ValueError, "checksum"):
            snapshots.restore(self.checkpoint, self.root / "bad")


class NativeTests(unittest.TestCase):
    def connect(self, *responses):
        lines = queue.Queue()
        lines.put("unrelated server log")
        stats = dict(ledger=1, efficient=1, held=28, checks=0, mismatches=0)
        for response in (dict(tick=12, metrics=stats), *responses):
            lines.put(PREFIX + json.dumps(response))
        lines.put(None)
        return NativeWorld(SimpleNamespace(stdin=io.StringIO()), lines)

    def test_bot_commands_do_not_step_world(self):
        reply = dict(tick=12, players=[dict(name="Ada")])
        world = self.connect(reply, reply, reply, reply, dict(tick=12, players=[]))
        world.spawn_bot("Ada", (1, 2, 3))
        world.summon_mob("minecraft:pig", (3, 2, 3), stationary=True)
        world.order_bot("Ada", "hunt", "minecraft:pig")
        self.assertEqual(world.bots(), reply["players"])
        self.assertEqual(world.remove_bot("Ada"), [])
        requests = [json.loads(s) for s in world.proc.stdin.getvalue().splitlines()][1:]
        self.assertEqual([r["op"] for r in requests], ["bot"] * 5)
        self.assertEqual([r["command"]["action"] for r in requests],
                         ["spawn", "summon", "order", "list", "remove"])
        self.assertTrue(requests[1]["command"]["stationary"])
        self.assertEqual(requests[2]["command"]["target"], "minecraft:pig")

    def test_bot_read_detects_tick_drift(self):
        with self.assertRaisesRegex(RuntimeError, "advanced"):
            self.connect(dict(tick=13, players=[])).bots()

    def test_blueprints_survive_a_new_instance_without_overwriting_the_library(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "source"
            library = root / "library"
            path = source / BLUEPRINTS / "drive.nbt"
            path.parent.mkdir(parents=True)
            path.write_bytes(b"fixture")
            world = self.connect(dict(tick=12, size=[2, 1, 1]))
            world.dest = source
            world.capture_blueprint("drive", (1, 2, 3), (2, 1, 1), library=library)
            stage_blueprints(root / "new", [library / "drive.nbt"])
            self.assertEqual((root / "new" / BLUEPRINTS / "drive.nbt").read_bytes(), b"fixture")
            with self.assertRaises(FileExistsError):
                stage_blueprints(root / "new", [library / "drive.nbt"])

    def test_blueprint_validation(self):
        world = self.connect(dict(tick=12, copies=1))
        for name in ("", "../drive", "a/b", "name.nbt", "a" * 65):
            with self.assertRaises(ValueError):
                world.capture_blueprint(name, (0, 0, 0), (1, 1, 1))
        with self.assertRaisesRegex(RuntimeError, "incomplete deployment"):
            world.deploy_blueprint("drive", [(0, 0, 0), (10, 0, 0)])

    def test_edits_are_fenced_before_live_reads(self):
        world = self.connect(dict(tick=12, applied=1), dict(tick=12, blocks=["minecraft:stone"]),
                             dict(tick=12, items=[]))
        world.set_block((2, 3, 4), "minecraft:stone")
        self.assertEqual(world.blocks([(2, 3, 4)]), ["minecraft:stone"])
        self.assertEqual(world.items((0, 0, 0), (5, 5, 5)), [])
        requests = [json.loads(s) for s in world.proc.stdin.getvalue().splitlines()]
        self.assertEqual([r["op"] for r in requests], ["status", "edit", "blocks", "items"])
        self.assertEqual(requests[1]["edits"][0]["pos"], [2, 3, 4])

    def test_timing_read_and_initial_assertion_before_ticket_metrics(self):
        pos = [1, 2, 3]
        stats = dict(ledger=1, efficient=1, held=0, checks=0, mismatches=0)
        timing = dict(pos=pos, hopper_cooldown=5, block_ticking=False, loaded=True)
        reply = dict(tick=12, ticks=0, metrics=stats, timeline=dict(
            events=[dict(tick=12, rows=[dict(pos=pos)])], failure=dict(tick=12, assertion=0)))
        world = self.connect(dict(tick=12, timing=timing), reply)
        self.assertEqual(world.timing(pos), timing)
        self.assertEqual(world.timeline([pos], ticks=5), reply)
        self.assertEqual(world.tick, 12)

    def test_timeline_early_stop_and_resume(self):
        a, b = [1, 2, 3], [1, 3, 3]
        stats = dict(ledger=1, efficient=1, held=28, checks=2, mismatches=0)
        events = [dict(tick=12, rows=[dict(pos=a), dict(pos=b)]),
                  dict(tick=14, rows=[dict(pos=b)])]
        failure = dict(tick=14, assertion=0, expected=True, actual=False)
        reply = dict(tick=14, ticks=2, metrics=stats, timeline=dict(events=events, failure=failure))
        world = self.connect(dict(tick=12, applied=1), reply,
                             dict(tick=15, ticks=1, metrics=dict(stats, checks=3), elapsed_ns=1))
        world.set_block(a, "minecraft:barrel")
        rule = dict(kind="equals", pos=b, path="/loaded", value=True)
        self.assertEqual(world.timeline([a, b], ticks=20, assertions=[rule]), reply)
        world.step(1)
        self.assertEqual(world.tick, 15)
        calls = [json.loads(s) for s in world.proc.stdin.getvalue().splitlines()]
        self.assertEqual([r["op"] for r in calls], ["status", "edit", "step", "step"])
        self.assertEqual(calls[2]["timeline"], dict(positions=[a, b], assertions=[rule]))

    def test_timeline_rejects_partial_or_invalid_history(self):
        pos = [1, 2, 3]
        stats = dict(ledger=1, efficient=1, held=28, checks=2, mismatches=0)
        start = dict(tick=12, rows=[dict(pos=pos)])
        for events in ([], [start, start], [dict(start, tick=13)], [start, dict(start, tick=15)],
                       [start, dict(tick=13, rows=[dict(pos=[9, 9, 9])])]):
            reply = dict(tick=14, ticks=2, metrics=stats, timeline=dict(events=events, failure=None))
            with self.subTest(events=events), self.assertRaises(RuntimeError):
                self.connect(reply).timeline([pos], ticks=2)
        reply["timeline"]["events"] = [start]
        with self.assertRaises(RuntimeError):
            self.connect(reply).timeline([pos], ticks=3)
        self.assertEqual(self.connect(reply).timeline([pos], ticks=2), reply)

    def test_watch_flushes_and_advances_only_actual_ticks(self):
        stats = dict(ledger=1, efficient=1, held=28, checks=2, mismatches=0)
        event = dict(tick=14, ticks=2, metrics=stats, matched=True, row=dict(pos=[1, 2, 3]))
        world = self.connect(dict(tick=12, applied=1), event, dict(event, ticks=0))
        world.set_block((1, 2, 3), "minecraft:barrel")
        condition = dict(kind="equals", path="/loaded", value=True)
        self.assertEqual(world.wait_until((1, 2, 3), condition, ticks=5), event)
        self.assertEqual(world.wait_until((1, 2, 3), condition, ticks=5)["ticks"], 0)
        self.assertEqual(world.tick, 14)
        requests = [json.loads(s) for s in world.proc.stdin.getvalue().splitlines()]
        self.assertEqual([r["op"] for r in requests], ["status", "edit", "step", "step"])
        self.assertEqual(requests[2]["until"], dict(pos=[1, 2, 3], condition=condition))

    def test_watch_timeout_requires_full_budget(self):
        stats = dict(ledger=1, efficient=1, held=28, checks=3, mismatches=0)
        event = dict(tick=15, ticks=3, metrics=stats, matched=False, row=dict(pos=[1, 2, 3]))
        condition = dict(kind="changed", path="/block")
        self.assertFalse(self.connect(event).wait_until([1, 2, 3], condition, ticks=3)["matched"])
        with self.assertRaisesRegex(RuntimeError, "invalid watch"):
            self.connect(event).wait_until([1, 2, 3], condition, ticks=4)
        with self.assertRaisesRegex(RuntimeError, "invalid watch"):
            self.connect(event).wait_until([1, 2, 4], condition, ticks=3)
        with self.assertRaisesRegex(RuntimeError, "invalid simulation state"):
            self.connect(dict(event, tick=16)).wait_until([1, 2, 3], condition, ticks=3)

    def test_step_checks_ledger_and_elapsed_time(self):
        stats = dict(ledger=1, efficient=1, held=28, checks=3, mismatches=0)
        result = dict(tick=15, ticks=3, elapsed_ns=7500000, metrics=stats)
        self.assertEqual(self.connect(result).step(3), 2.5)
        stats["mismatches"] = 1
        with self.assertRaisesRegex(RuntimeError, "invalid simulation state"):
            self.connect(result).step(3)

    def test_failed_edit_does_not_start_simulation(self):
        world = self.connect(dict(error="edit failed", applied=0))
        world.drop((1, 2, 3), "minecraft:sand", 4)
        with self.assertRaisesRegex(RuntimeError, "edit failed"):
            world.step(4)
        self.assertNotIn('"step"', world.proc.stdin.getvalue())

    def test_server_iterations_are_not_world_ticks(self):
        stats = dict(ledger=1, efficient=1, held=28, checks=400, mismatches=0)
        world = self.connect(dict(tick=12, ticks=400, elapsed_ns=10, metrics=stats))
        with self.assertRaisesRegex(RuntimeError, "invalid simulation state"):
            world.step(400)

    def test_read_must_stay_on_the_same_tick(self):
        world = self.connect(dict(tick=13, blocks=["minecraft:stone"]))
        with self.assertRaisesRegex(RuntimeError, "advanced during read"):
            world.blocks([(2, 3, 4)])

    def test_inspector_checks_order_and_flushes_slot_edits(self):
        pos = (1, 2, 3)
        row = dict(pos=list(pos), loaded=True, inventory=dict(size=27, stacks=[]))
        world = self.connect(dict(tick=12, applied=1), dict(tick=12, inspect=[row]))
        world.put(pos, 4, "minecraft:iron_ingot", 16)
        self.assertEqual(world.inspect([pos]), [row])
        edit = json.loads(world.proc.stdin.getvalue().splitlines()[1])
        self.assertEqual(edit["edits"], [dict(kind="put", pos=list(pos), slot=4,
                                               item="minecraft:iron_ingot", count=16)])
        with self.assertRaisesRegex(RuntimeError, "wrong positions"):
            self.connect(dict(tick=12, inspect=[row])).inspect([(3, 2, 1)])


class ServerTests(unittest.TestCase):
    def test_rejected_edit_prevents_sprint(self):
        world = world_with("Could not set the block")
        world.set_block((1, 2, 3), "minecraft:air")
        with self.assertRaisesRegex(RuntimeError, "setblock"):
            world.step(400)
        self.assertNotIn("tick sprint", world.proc.stdin.getvalue())

    def test_tick_fence(self):
        world = world_with("Changed the block at 1, 2, 3", "The game time is 17")
        world.set_block((1, 2, 3), "minecraft:air")
        with self.assertRaisesRegex(RuntimeError, "advanced during edit"):
            world.step(400)

    def test_check_each_window_from_real_start(self):
        for tick, checks, errors, held in [(407, 400, 0, 28), (408, 400, 0, 28),
                                          (407, 399, 0, 28), (407, 400, 1, 28),
                                          (407, 400, 0, 0)]:
            world = world_with("Sprint completed with 400 ticks per second, or 2.5 ms per tick",
                               f"holding {held} chunks", f"ledger: checks {checks}, mismatches {errors}",
                               f"The game time is {tick}")
            world.tick = 7
            if (tick, checks, errors, held) == (407, 400, 0, 28):
                self.assertEqual(world.step(400), 2.5)
            else:
                with self.assertRaises(RuntimeError):
                    world.step(400)

    def test_no_multiline_commands(self):
        world = world_with()
        with self.assertRaises(ValueError):
            world.set_block((1, 2, 3), "minecraft:air\nstop")
        self.assertEqual(world.proc.stdin.getvalue(), "")


class WashTests(unittest.TestCase):
    def test_alpha_fixture_matches_original_commands(self):
        world = Mock()
        fan_wash.run(world, 4)
        self.assertEqual(world.sample.call_args_list, [call(400, 4)] * 3)
        self.assertEqual(world.set_block.call_count, 512)
        self.assertEqual(world.drop.call_count, 192)
        self.assertEqual(world.drop.call_args_list[0],
                         call((133.5, 180.2, -350.5), "minecraft:gravel", 16))
        self.assertEqual(world.drop.call_args_list[-1],
                         call((133.5, 225.2, -336.5), "minecraft:sand", 16))

    def setUp(self):
        self.items = [(x+2.5, y+0.1, z+0.5, "minecraft:flint", 1, 42)
                      for x, y, z in fan_wash.CELLS]

    def test_negative_z_and_duplicate_cell(self):
        self.assertEqual(fan_wash.verify(self.items)["cells"], 128)
        self.items[0] = self.items[1]
        with self.assertRaisesRegex(ValueError, "wrong cells"):
            fan_wash.verify(self.items)

    def test_leftover_input(self):
        self.items.append((133.5, 180, -350.5, "minecraft:gravel", 1, 10))
        with self.assertRaisesRegex(ValueError, "unexpected output"):
            fan_wash.verify(self.items)

    def test_duplicate_stack_and_age_are_detected(self):
        baseline = dict(items=self.items, phases={})
        for other in (self.items + self.items[:1], [(*self.items[0][:-1], 41)] + self.items[1:]):
            with self.assertRaisesRegex(ValueError, "item delta"):
                compare(baseline, dict(items=other, phases={}))
