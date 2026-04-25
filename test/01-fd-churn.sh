#!/bin/bash
# 01-fd-churn: open many FDs in a dedicated cgroup, hold, then close.
# Verifies steady-state per-cgroup count agrees with /proc.
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
. "$DIR/lib.sh"

NAME="cgfd-test-01"
SCOPE="/sys/fs/cgroup/${NAME}"
RUNDIR="$RESULTS/01-fd-churn"
mkdir -p "$RUNDIR"

cleanup() {
    [ -n "${TGID:-}" ] && kill -KILL "$TGID" 2>/dev/null || true
    [ -n "${COLLECTOR_PID:-}" ] && stop_collector "$COLLECTOR_PID"
    rmscope "$NAME"
}
trap cleanup EXIT

# Enable controllers so we can put a task in a child cgroup.
echo "+pids" > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null || true
mkscope "$NAME"

COLLECTOR_PID=$(start_collector "$RUNDIR/collector.jsonl")
wait_snapshots "$RUNDIR/collector.jsonl" 2

# Spawn a worker that opens 200 fds and idles. We'll kill it later.
python3 -c '
import os, time
print(f"PID={os.getpid()}", flush=True)
fds = [os.open("/dev/null", os.O_RDONLY) for _ in range(200)]
while True: time.sleep(1)
' &
TGID=$!

# Move worker into the test cgroup.
echo "$TGID" > "$SCOPE/cgroup.procs"
sleep 1.5  # let inotify pick up the cgroup, hooks register fds, snapshot tick

# Capture observed and ground truth.
ground_truth "$RUNDIR/truth-after-open.json"
collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/observed-after-open.json"

echo "=== After opening 200 fds in $NAME ==="
compare_truth "$RUNDIR/truth-after-open.json" "$RUNDIR/observed-after-open.json" 5
RC1=$?

# Kill worker; teardown via put_files_struct hook.
kill -KILL "$TGID"
wait "$TGID" 2>/dev/null || true
TGID=""

sleep 1.5

ground_truth "$RUNDIR/truth-after-close.json"
collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/observed-after-close.json"

echo
echo "=== After worker exited (cgroup empty) ==="
compare_truth "$RUNDIR/truth-after-close.json" "$RUNDIR/observed-after-close.json" 5
RC2=$?

stop_collector "$COLLECTOR_PID"
COLLECTOR_PID=""

echo
echo "TEST 01 RC1=$RC1 RC2=$RC2"
exit $((RC1 + RC2))
