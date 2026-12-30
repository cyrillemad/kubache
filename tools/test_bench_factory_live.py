"""Regression checks for the dedicated-server press benchmark."""
import re
import unittest

from bench_factory_live import reports, stock


class LiveTest(unittest.TestCase):
    def lane(self, ingots=61, target=1, belt="create:iron_sheet x1, minecraft:iron_ingot x1"):
        return [
            f'0, 101, -1 has the following block data: [{{id: "minecraft:iron_ingot", count: {ingots}}}]',
            f'0, 101, 5 has the following block data: [{{count: {target}, id: "create:iron_sheet"}}]',
            f"belts 1: {belt}",
        ]

    def measure(self, rows):
        replies = iter(rows)
        return stock(lambda cmd: None, lambda pattern: re.search(pattern, next(replies)), (0, 100, 0, 1))

    def test_travelling_items(self):
        self.assertEqual(self.measure(self.lane()), [
            dict(source=61, target=1, belt={"create:iron_sheet": 1, "minecraft:iron_ingot": 1})])
        self.assertEqual(self.measure(self.lane(0, 64, ""))[0]["belt"], {})

    def test_dupe_loss_and_unexpected_product(self):
        for row in (self.lane(62), self.lane(60), self.lane(belt="minecraft:stick x2")):
            with self.assertRaises(RuntimeError):
                self.measure(row)

    def test_window_values(self):
        log = """
[main] [probe] report over 200 server ticks
[main] [probe] t factory.graph_update 1.5 us/tick 0.01 calls/tick max 300.1 us
[main] [probe] n factory.live_motion_ticks 7.01/tick
[main] [probe] report over 200 server ticks
[main] [probe] t factory 15.1 us/tick 1.00 calls/tick max 800.0 us
"""
        self.assertEqual(reports(log), [
            {"factory.graph_update": 1.5, "factory.graph_update.calls": 0.01,
             "factory.live_motion_ticks": 7.01}, {"factory": 15.1, "factory.calls": 1.0}])


if __name__ == "__main__":
    unittest.main()
