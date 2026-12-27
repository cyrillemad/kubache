"""Checks for the fresh-world controls, independent of a running game."""
import copy
import unittest
from types import SimpleNamespace

import multicore_stand as mc


class MulticoreStandTest(unittest.TestCase):
    def setUp(self):
        self.scene = mc.scenario("T7", 32)
        self.samples = [dict(paused=False, positions={"Observer0": [1027, 160, 1026],
                                                     "Walker0": [i * mc.SPEED, 95, 10]})
                        for i in range(10)]
        self.data = dict(spans=[{"name": "level_tick"}], entities=[dict(name="minecraft:cow", count=32)],
                         mobs=[dict(name="minecraft:cow", mobs_ticked=32)],
                         clients=[dict(name=n, left=None) for n in ("Walker0", "Observer0")],
                         meta=dict(players=2, seconds=10, stop=dict(reason="normal")),
                         health=[dict(field="h:players", values=[2] * 10), dict(field="h:tps", values=[20] * 10),
                                 dict(field="h:mspt_avg", values=[13] * 10)])

    def test_population_and_route_controls(self):
        self.assertEqual([mc.scenario(f"T{i}", 32)["players"] for i in range(9)], [0, 1, 2, 2, 1, 1, 1, 2, 2])
        self.assertEqual(mc.scenario("T5", 32), dict(mc.scenario("T6", 32), pregen=True, scene="T5"))
        self.assertEqual(mc.scenario("T7", 0), dict(self.scene, cows=0))
        self.assertEqual(mc.scenario("T7", 32, True), dict(self.scene, pregen=True))
        with self.assertRaises(ValueError):
            mc.scenario("T6", 32, True)
        self.assertEqual(mc.player_names(mc.scenario("T1", 0, at_spawn=True)), {"Still0"})
        with self.assertRaises(ValueError):
            mc.scenario("T4", 32, at_spawn=True)

    def test_arrival_profile_includes_teleport_and_warmup_only_when_requested(self):
        opts = SimpleNamespace(scene="T9", seconds=15, warmup=25, capture_arrival=False)
        self.assertEqual(mc.profile_seconds(opts), 15)
        opts.capture_arrival = True
        self.assertEqual(mc.profile_seconds(opts), 42)
        opts.scene = "T7"
        with self.assertRaises(ValueError):
            mc.profile_seconds(opts)
        opts.scene, opts.seconds = "T9", 600
        with self.assertRaises(ValueError):
            mc.profile_seconds(opts)

    def test_requires_distinct_routes(self):
        samples = [dict(paused=False, positions={"Walker0": [i * mc.SPEED, 95, 10],
                                                 "Walker1": [-i * mc.SPEED, 95, 10]}) for i in range(10)]
        mc.check_route(samples, mc.scenario("T8", 0), 10)
        samples[-1]["positions"]["Walker1"][0] *= -1
        with self.assertRaisesRegex(ValueError, "diverge"):
            mc.check_route(samples, mc.scenario("T8", 0), 10)
        self.samples[4]["positions"]["Walker0"] = [1010, 100, 1010]
        with self.assertRaisesRegex(ValueError, "approached"):
            mc.check_route(self.samples, self.scene, 10)

    def test_two_nearby_observers_are_the_control(self):
        samples = [dict(paused=False, positions={"Observer0": [1026.5, 160, 1026.5],
                                                 "Observer1": [1027.5, 160, 1026.5]}) for _ in range(10)]
        mc.check_route(samples, mc.scenario("T2", 0), 10)

    def test_three_separate_explorers(self):
        samples = [dict(paused=False, positions={f"Walker{i}": [x * (1 + t / 180), 180, z * (1 + t / 180)]
                                                 for i, (x, z) in enumerate(mc.TRIO_STARTS)}) for t in range(10)]
        for pregen in (True, False):
            mc.check_route(samples, mc.scenario("T9", 0, pregen), 10)
        samples[4]["positions"]["Walker2"] = samples[4]["positions"]["Walker1"]
        with self.assertRaisesRegex(ValueError, "overlap"):
            mc.check_route(samples, mc.scenario("T9", 0), 10)

    def test_explorer_delivery_keeps_stalled_player_separate(self):
        samples = [dict(explorers=[dict(name=f"Walker{i}", unique=100 + i * t, waited_ticks=30 + t)
                                   for i in range(3)]) for t in (0, 5)]
        samples[1]["explorers"].reverse()
        delivery = mc.explorer_delivery(samples, 3)
        self.assertEqual(delivery["Walker0"], dict(unique=0, waited_ticks=5))
        self.assertEqual(delivery["Walker2"], dict(unique=10, waited_ticks=5))
        samples[0]["explorers"].pop()
        with self.assertRaisesRegex(ValueError, "missing per-explorer"):
            mc.explorer_delivery(samples, 3)

    def test_rejects_aborted_profile_or_disconnect(self):
        for field in ("stop", "left", "mspt"):
            data = copy.deepcopy(self.data)
            if field == "stop":
                data["meta"]["stop"] = None
            elif field == "left":
                data["clients"][0]["left"] = 9.8
            else:
                data["health"][2]["values"] = [None] * 10
            with self.assertRaises(ValueError):
                mc.validate(data, self.scene, 10)

    def test_verified_farm_and_exploration(self):
        mc.check_route(self.samples, self.scene, 10)
        mc.validate(self.data, self.scene, 10)

    def test_projection_uses_matching_times_and_distinguishes_zero_from_missing(self):
        data = dict(health=[dict(field="h:tps", t=[0, 1, 2, 3], values=[20, 10, 0, 20])],
                    projection=[dict(field=f"x:mob_projection{{kind={key}}}", unit="per_s",
                                     t=[1, 2, 3], values=series)
                                for key, series in (("breathing", [0, 5, 0]),
                                                    ("rebuilds", [5, 10, None]),
                                                    ("rows", [200, 300, 400]))])
        self.assertEqual(mc.projection_per_tick(data), dict(samples=1, breathing=0, rebuilds=0.5, rows=20))
        data["projection"].pop()
        self.assertIsNone(mc.projection_per_tick(data))

    def test_post_counts_require_both_series_and_preserve_zero(self):
        data = dict(health=[dict(field="h:tps", t=[0], values=[20])],
                    projection=[dict(field=f"x:mob_projection{{kind={key}}}", unit="per_s",
                                     t=[0], values=[value])
                                for key, value in (("breathing", 0), ("rows", 0), ("rebuilds", 0),
                                                   ("post_skips", 4000), ("handoffs", 0))])
        self.assertEqual(mc.projection_per_tick(data)["post_skips"], 200)
        self.assertEqual(mc.projection_per_tick(data)["handoffs"], 0)
        data["projection"].pop()
        self.assertIsNone(mc.projection_per_tick(data))

    def test_stalled_bot_and_vertical_motion_are_not_exploration(self):
        self.samples[-1]["positions"]["Walker0"] = [0, 200, 10]
        with self.assertRaisesRegex(ValueError, "moved only"):
            mc.check_route(self.samples, self.scene, 10)

    def test_spawn_attempts_are_distinct_from_spawns(self):
        data = dict(health=[dict(field="h:tps", t=[0, 1], values=[20, 10])],
                    spawning=[dict(field=f"x:natural_spawning.{key}", unit="per_s", t=[0, 1], values=rates)
                              for key, rates in (("attempts", [1000, 500]), ("spawns", [0, 2]))])
        self.assertEqual(mc.spawning_per_tick(data), dict(samples=2, attempts=50, spawns=0.1))
        data["spawning"][0]["unit"] = "count"
        self.assertIsNone(mc.spawning_per_tick(data))

    def test_spawn_list_comparison_requires_both_series_and_a_working_control(self):
        data = dict(health=[dict(field="h:tps", t=[1], values=[20])],
                    spawning=[dict(field=f"x:natural_spawning.{key}", unit="per_s", t=[1], values=[rate])
                              for key, rate in (("attempts", 80), ("spawns", 0), ("lists", 40))],
                    spans=[dict(name="sn_lists")])
        self.assertIsNone(mc.spawning_per_tick(data))
        data["spawning"].append(dict(field="x:natural_spawning.copies", unit="per_s", t=[1], values=[0]))
        data["spawning_per_tick"] = mc.spawning_per_tick(data)
        self.assertEqual(data["spawning_per_tick"]["lists"], 2)
        mc.check_spawn_control(data, False, True)
        with self.assertRaisesRegex(ValueError, "did not copy"):
            mc.check_spawn_control(data, True, True)
        data["spawning_per_tick"]["copies"] = 2
        mc.check_spawn_control(data, True, True)
        data["spans"].clear()
        with self.assertRaisesRegex(ValueError, "timings"):
            mc.check_spawn_control(data, True, True)

    def test_rejects_missing_players_pause_and_wrong_farm(self):
        for bad in (dict(paused=True), dict(positions={}),
                    dict(positions=dict(self.samples[0]["positions"], Observer0=[200, 64, 15]))):
            samples = copy.deepcopy(self.samples)
            samples[4].update(bad)
            with self.assertRaises(ValueError):
                mc.check_route(samples, self.scene, 10)

    def test_rejects_truncated_capture_and_missing_animals(self):
        for field in ("health", "entities", "spans", "mobs"):
            data = copy.deepcopy(self.data)
            if field == "health":
                data[field][0]["values"] = [2]
            else:
                data[field] = []
            with self.assertRaises(ValueError):
                mc.validate(data, self.scene, 10)
