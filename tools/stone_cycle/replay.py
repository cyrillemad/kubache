"""Emit console instructions for a controlled 48 RPM Alpha workshop replay."""
from pathlib import Path

ROOT = Path(__file__).resolve().parent
FREEZE, THAW = 1000, 2500
SAMPLES = sorted({*range(100, 8801, 100), 3050, 4950, 5580, 6580, 8830})
CONTROL = sorted({*range(50, 6551, 100), 500, 2600, 5580, 6580})
OUTPUTS = [(695, 105), (702, 105), (698, 113), (705, 112), (726, 112), (714, 105), (713, 105)]


def commands(control=False):
    """On an isolated copy, after 10. Wait for every sprint to finish."""
    startup = (ROOT / "11_refinery.txt").read_text(encoding="utf8").splitlines()
    yield from startup[:startup.index("tick sprint 500")]
    yield "time query gametime"
    now = 0
    for tick in (CONTROL if control else SAMPLES):
        yield f"tick sprint {tick - now}"
        now = tick
        yield "time query gametime"
        for x, y in OUTPUTS:
            yield f"data get block {x} {y} -2308 Items"
        yield "data get block 713 107 -2308"
        yield "data get block 713 110 -2308 DepotState"
        yield "data get block 713 110 -2309 Items"
        yield "data get block 715 111 -2308 Theory"
        yield "data get block 688 64 -2314 FluidTank"
        yield "create_debug station 0 0 0 trains"
        if tick in (500, 2600, 6580):
            for y in (71, 72, 73):
                yield f"data get block 130 {y} -189 DistillationTank"
        if not control and tick == FREEZE:
            yield "setblock 714 111 -2308 minecraft:packed_ice"
        elif not control and tick == THAW:
            yield "setblock 714 111 -2308 minecraft:water"
    final = (ROOT / "12_round_trip.txt").read_text(encoding="utf8").splitlines()
    yield from final[final.index("tick sprint 2250") + 1:]


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--control", action="store_true", help="no ice, shifted checkpoints")
    print(*commands(parser.parse_args().control), sep="\n")
