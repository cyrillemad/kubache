"""Regression checks for the dedicated-server press benchmark."""
import re
import unittest

from bench_factory_live import (TICKETS, build_route, check_handoffs, drain_cost, paired_stock,
                                reports, route_stock, stock, verify_profile)
from bench_factory_saves import compare, nbt
from bench_factory_suite import (clock_spread, closed_fuel, connected_transport, lazy_display,
                                 server_transport, summarize)


class SaveTest(unittest.TestCase):
    def test_equal_compounds_keep_type_and_float_bits(self):
        def root(*entries):
            return nbt(b"\x0a\0\0" + b"".join(entries) + b"\0")

        zero = b"\x05\0\x01x\0\0\0\0"
        flag = b"\x01\0\x01y\x01"
        self.assertEqual(root(zero, flag), root(flag, zero))
        self.assertNotEqual(root(zero), root(b"\x03" + zero[1:]))
        self.assertNotEqual(root(zero), root(zero[:4] + b"\x80\0\0\0"))
        with self.assertRaises(ValueError):
            root(zero, zero)
        with self.assertRaises(ValueError):
            root(zero[:-2])

    def test_removed_position_and_changed_belt_are_both_reported(self):
        old = ({1: {b"ItemPosition": (5, b"\x3f\0\0\0")}}, {2: 4})
        new = ({1: {}}, {2: 3})
        self.assertEqual(compare(old, new), [("entities", 1, ["ItemPosition"]), ("belts", 2, [])])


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

    def test_suite_rejects_changed_inventory_even_when_mspt_improves(self):
        warm = dict(tick=200, tickets=2, checks=200)
        sample = dict(tick=600, tickets=2, checks=600, stock=[self.lane()], mspt=10)
        base = dict(warm=warm, samples=[sample], mode="base")
        live = dict(warm=warm, samples=[dict(sample, mspt=5)], mode="live")
        self.assertEqual(summarize([base, live])["live"]["mspt"], 5)
        live["samples"][0]["stock"] = [self.lane(62)]
        with self.assertRaises(RuntimeError):
            summarize([base, live])

    def test_chunk_tickets_in_both_modes(self):
        self.assertEqual(re.search(TICKETS, "holding 0 of max 64 chunks")[1], "0")
        self.assertEqual(re.search(TICKETS, "holding 28 chunks (uncapped)")[1], "28")

    def test_single_publication_per_controller(self):
        press = (139, 170, -349, 2)
        a = "[math] offline controller=[139, 170, -349] dim=0 apply=true elapsed=2400\n"
        b = a.replace("139", "142")
        check_handoffs(a + b, press)
        for text in (a, a + b + a, a + b.replace("true", "false")):
            with self.assertRaises(RuntimeError):
                check_handoffs(text, press)

    def test_drain_cost_uses_each_window_duration_and_excludes_other_timers(self):
        log = """
[probe] report over 200 server ticks
[probe] t create::glue::kinetics::Kinetics 11.0 us/tick 1.00 calls/tick max 2031.0 us
[probe] t factory.offline_settle 10.0 us/tick 0.01 calls/tick max 1997.1 us
[probe] report over 50 server ticks
[probe] t factory.offline_settle 20.0 us/tick 0.02 calls/tick max 999.5 us
[probe] t create::glue::kinetics::Kinetics 25.0 us/tick 1.00 calls/tick max 1100.0 us
[probe] t factory 50.0 us/tick 1.00 calls/tick max 2200.0 us
"""
        self.assertEqual(drain_cost(log), dict(solver_total_us_approx=3000.0,
                                               longest_solver_us=1997.1, kinetics_peak_us=2031.0, windows=2))
        with self.assertRaises(RuntimeError):
            drain_cost("[probe] t factory.offline_settle 3.2 us/tick")

    def test_common_output_is_counted_once(self):
        def measure(sheets):
            lines = iter([
                '139, 171, -350 has the following block data: [{id: "minecraft:iron_ingot", count: 6}]',
                '139, 171, -338 has the following block data: [{id: "minecraft:iron_ingot", count: 6}]',
                '139, 171, -344 has the following block data: [{id: "create:iron_sheet", count: %d}]' % sheets,
                "belts 1: create:iron_sheet x1, minecraft:iron_ingot x2",
                "belts 1: create:iron_sheet x1, minecraft:iron_ingot x2",
            ])
            return paired_stock(lambda _: None, lambda p: re.search(p, next(lines)), (139, 170, -349, 1), 12)
        self.assertEqual(measure(6), [dict(source=[6, 6], target=6, belt=[3, 3])])
        for n in (5, 7):
            with self.assertRaises(RuntimeError):
                measure(n)

    def test_split_counts_the_shared_input_once(self):
        def measure(ingots):
            lines = iter([
                '139, 171, -350 has the following block data: [{id: "create:iron_sheet", count: 3}]',
                '139, 171, -338 has the following block data: [{id: "create:iron_sheet", count: 4}]',
                '139, 171, -344 has the following block data: [{id: "minecraft:iron_ingot", count: %d}]' % ingots,
                "belts 1: create:iron_sheet x1, minecraft:iron_ingot x2",
                "belts 1: create:iron_sheet x1, minecraft:iron_ingot x1",
            ])
            return paired_stock(lambda _: None, lambda p: re.search(p, next(lines)),
                                (139, 170, -349, 1), 12, split=True)
        self.assertEqual(measure(11), [dict(source=[11], target=7, outputs=[3, 4], belt=[3, 2])])
        for n in (10, 12):
            with self.assertRaises(RuntimeError):
                measure(n)

    def test_blocked_sheet_remains_on_its_belt(self):
        def measure(belt):
            lines = iter([
                '139, 171, -350 has the following block data: []',
                '139, 171, -338 has the following block data: []',
                '139, 171, -344 has the following block data: [' +
                ', '.join(['{id: "create:iron_sheet", count: 64}'] * 27) + ']',
                "belts 1: ", f"belts 1: {belt}",
            ])
            return paired_stock(lambda _: None, lambda p: re.search(p, next(lines)),
                                (139, 170, -349, 1), 12, scarce=True)
        self.assertEqual(measure("create:iron_sheet x1"), [
            dict(source=[0, 0], target=23, belt=[0, 1])])
        with self.assertRaises(RuntimeError):
            measure("")

    def test_five_belts_in_one_chunk_and_no_residual_items(self):
        site = (139, 170, -350)
        commands, steps = [], []
        build_route(commands.append, steps.append, site)
        self.assertEqual(steps, [10, 10])
        self.assertEqual(sum("create:belt[" in c for c in commands), 13)
        self.assertEqual(sum("create:creative_motor" in c for c in commands), 5)
        for command in commands:
            _, x, _, z, _ = command.split()
            self.assertEqual((int(x) // 16, int(z) // 16), (8, -22))

        def check(last_belt):
            lines = iter(["139, 171, -351 has the following block data: []",
                          '139, 171, -337 has the following block data: [{id: "minecraft:iron_ingot", count: 2}]',
                          *(["belts 1: "] * 4), "belts 1: " + last_belt])
            return route_stock(commands.append, lambda p: re.search(p, next(lines)), site, 2)

        self.assertEqual(check("")["target"], 2)
        with self.assertRaises(RuntimeError):
            check("minecraft:iron_ingot x1")

    def test_restart_requires_exactly_one_ingot_in_transit(self):
        def check(on_belt):
            lines = iter(["139, 171, -351 has the following block data: []",
                          "139, 171, -337 has the following block data: []",
                          "belts 1: ", "belts 1: " + on_belt, *(["belts 1: "] * 3)])
            return route_stock(lambda _: None, lambda p: re.search(p, next(lines)),
                               (139, 170, -350), 1, travelling=1)

        self.assertEqual(check("minecraft:iron_ingot x1")["belts"], [0, 1, 0, 0, 0])
        for bad in ("", "minecraft:iron_ingot x2", "create:iron_sheet x1"):
            with self.assertRaises(RuntimeError):
                check(bad)

    def test_profile_reports_both_switches_and_clean_rollback(self):
        commands = []

        def run(line, expected="efficient"):
            return verify_profile(commands.append, lambda p: re.search(p, line), expected)

        line = ("factory profile=efficient save_delta=1 pipe_events=1 belts=new "
                "patched=450 fallback=1 skipped=13000")
        self.assertEqual(run(line)["patched"], 450)
        self.assertEqual(commands, ["create_debug factory"])
        for bad in (line.replace("pipe_events=1", "pipe_events=0"),
                    line.replace("save_delta=1", "save_delta=0"), line.replace("new", "old")):
            with self.assertRaises(RuntimeError):
                run(bad)
        off = ("factory profile=standard save_delta=0 pipe_events=0 belts=new "
               "patched=0 fallback=0 skipped=0")
        self.assertEqual(run(off, "standard")["skipped"], 0)
        with self.assertRaises(RuntimeError):
            run(off.replace("skipped=0", "skipped=2"), "standard")

    def test_connected_route_requires_every_handoff_and_stack(self):
        trace = "route lines=125 ticks=12823 transfers=992 delivered=36 skipped_line_ticks=16257"
        base = trace
        trace += ("\nforecast hops=124 spans=2 initial=12520 resumed=12529 actual=12529 "
                  "delivered_at=12643 cancelled=1 missed=0 executed=125")
        self.assertEqual(connected_transport(trace)["transfers"], 992)
        for bad in (base, trace.replace("actual=12529", "actual=12530"),
                    trace.replace("executed=125", "executed=0"), trace.replace("12643", "12529"), trace.replace("missed=0", "missed=1")):
            with self.assertRaises(RuntimeError):
                connected_transport(bad)
        for bad in (trace + trace, trace.replace("992", "991"), trace.replace("36", "37"),
                    trace.replace("16257", "0")):
            with self.assertRaises(RuntimeError):
                connected_transport(bad)

    def test_closed_fuel_keeps_existing_tank_and_completed_output(self):
        line = ("closed ticks=72000 boundaries=13092 stops=6546 starts=6545 "
                "moved=19635 burned=19636 tank=0 andesite=10000")
        self.assertEqual(closed_fuel(line)["starts"], 6545)
        for bad in (line + line, line.replace("19636", "19635"), line.replace("10000", "9999")):
            with self.assertRaises(RuntimeError):
                closed_fuel(bad)

    def test_server_transport_requires_both_read_patterns(self):
        first = "server_free read=0 normal_us=100 projected_us=70 skipped=11815\n"
        trace = first + first.replace("read=0", "read=1")
        self.assertTrue(server_transport(trace)[1]["read_each_tick"])
        for bad in (first, first + first, trace.replace("11815", "12500")):
            with self.assertRaises(RuntimeError):
                server_transport(bad)

    def test_lazy_requires_complete_views_and_unchanged_clock_payload(self):
        trace = "".join(f"visible={v} normal_us=100 lazy_us=75 checks={v * 800} "
                        "normal_bytes=15358 lazy_bytes=15358\n" for v in (0, 13, 125))
        self.assertEqual(lazy_display(trace, 15118)[2]["checks"], 100000)
        for log in (trace.split("\n", 1)[1], trace.replace("10400", "0"),
                    trace.replace("lazy_bytes=15358", "lazy_bytes=15359"),
                    trace.replace("15358", "15118")):
            with self.assertRaises(RuntimeError):
                lazy_display(log, 15118)

    def test_clock_requires_both_latency_profiles(self):
        stable = "screens=50 jitter=0 raw_p95_blocks=0.125 sync_p95_blocks=0 requests=500\n"
        jitter = "screens=50 jitter=1 raw_p95_blocks=0.125 sync_p95_blocks=0.03125 requests=500\n"
        self.assertEqual(clock_spread(stable + jitter)[1]["sync_p95_blocks"], 0.03125)
        for log in (stable, stable + jitter.replace("0.03125", "0.125"), stable + jitter.replace("500", "0")):
            with self.assertRaises(RuntimeError):
                clock_spread(log)

    def test_window_values(self):
        log = """
[main] [probe] report over 200 server ticks
[main] [probe] t factory.graph_update 1.5 us/tick 0.01 calls/tick max 300.1 us
[main] [probe] n factory.live_motion_ticks 7.01/tick
[main] [probe] peak factory.route_eta_ticks 12520
[main] [probe] report over 200 server ticks
[main] [probe] t factory 15.1 us/tick 1.00 calls/tick max 800.0 us
"""
        self.assertEqual(reports(log), [
            {"factory.graph_update": 1.5, "factory.graph_update.calls": 0.01,
             "factory.live_motion_ticks": 7.01, "factory.route_eta_ticks.peak": 12520}, {"factory": 15.1, "factory.calls": 1.0}])


if __name__ == "__main__":
    unittest.main()
