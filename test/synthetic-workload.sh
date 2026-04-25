#!/bin/bash
# Synthetic FD-pressure generator. Two patterns combined:
#
#  1. Slow leak: a long-running python process holds an
#     ever-growing list of open()'d /dev/null fds, +N per second.
#
#  2. Cyclical churn: short-lived python processes spawn at a
#     sinusoidal rate; each opens a burst of fds, sleeps briefly,
#     and exits. Their fds appear (via dup_fd) and disappear (via
#     put_files_struct) showing as fast wiggle on top of the leak.
#
# Run inside a fresh systemd-run scope, e.g.:
#   systemd-run --scope -u fd-leak-demo.scope bash test/synthetic-workload.sh

set -uo pipefail

DURATION="${DURATION:-360}"          # total run length (s)
LEAK_PER_SEC="${LEAK_PER_SEC:-3}"    # fds leaked per second (steady ramp)
CHURN_PEAK="${CHURN_PEAK:-80}"       # max extra fds in a churn burst
CHURN_PERIOD="${CHURN_PERIOD:-25}"   # full churn period (s)

cleanup() {
    pkill -P $$ 2>/dev/null || true
}
trap cleanup EXIT

# (1) Slow leak driver — single python process that keeps appending
# fds to a list it never closes. Stays in our cgroup so its fds are
# attributed here.
python3 -u <<PYEOF &
import os, time, sys
fds = []
DURATION = $DURATION
RATE = $LEAK_PER_SEC
sys.stdout.write(f"leaker pid={os.getpid()} starting\n"); sys.stdout.flush()
end = time.monotonic() + DURATION
while time.monotonic() < end:
    for _ in range(RATE):
        fds.append(os.open("/dev/null", os.O_RDONLY))
    time.sleep(1.0)
for f in fds:
    os.close(f)
PYEOF
LEAKER_PID=$!

# (2) Churn driver — fires a burst process at sinusoidal cadence.
end=$((SECONDS + DURATION))
while [ "$SECONDS" -lt "$end" ]; do
    phase=$(( SECONDS % CHURN_PERIOD ))
    n=$(awk -v p="$phase" -v T="$CHURN_PERIOD" -v peak="$CHURN_PEAK" '
        BEGIN { x = p / T; printf "%d", int(peak * (0.5 + 0.5*sin(2*3.14159265*x))) }
    ')
    if [ "$n" -gt 0 ]; then
        ( python3 -c "
import os, time
fds = [os.open('/dev/null', os.O_RDONLY) for _ in range($n)]
time.sleep(0.6)
" >/dev/null 2>&1 ) &
    fi
    sleep 0.4
done

wait "$LEAKER_PID" 2>/dev/null || true
