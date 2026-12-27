#!/usr/bin/env bash
# A/B of Create's kinetic instancing (KUBACHE_KINETIC_INSTANCING) on the gears benchmark.
# Usage: tools/ab_gears.sh [sizes] [seconds]
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CTL="$ROOT/core/target/release/sunrise-ctl.exe"
SIZES=${1:-0,1000,10000,50000}
SECONDS_PER_RUN=${2:-10}
export SUNRISE_HOME="$ROOT/.local/home"
for mode in off on; do
  (cd "$ROOT/.local/game" && KUBACHE_KINETIC_INSTANCING=$mode "$CTL" launch \
      --game "$ROOT/core/target/release/kubache.exe" --world kubache-bench --seed 1234 --creative --wait \
      --resources "$ROOT/.local/resources" --home "$ROOT/.local/home" > /dev/null)
  python "$ROOT/tools/bench_gears.py" --ctl "$CTL" --sizes "$SIZES" --seconds "$SECONDS_PER_RUN" --label "instancing-$mode"
  "$CTL" quit > /dev/null || true
  sleep 5
done
