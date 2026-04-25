#!/bin/bash
# Simplified combined-stress: fork/exit + cgroup churn for ~10s, verify
# steady state.
set -uo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
. "$DIR/lib.sh"

PARENT="cgfd-test-06b"
PROOT="/sys/fs/cgroup/${PARENT}"
RUNDIR="$RESULTS/06b-stress-simple"
mkdir -p "$RUNDIR"
DURATION=${DURATION:-10}

cleanup() {
    pkill -KILL -P $$ 2>/dev/null || true
    sleep 0.5
    [ -n "${COLLECTOR_PID:-}" ] && stop_collector "$COLLECTOR_PID"
    for d in "${PROOT}"/* ; do rmdir "$d" 2>/dev/null || true; done
    rmscope "$PARENT"
}
trap cleanup EXIT

echo "+pids" > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null || true
mkscope "$PARENT"
echo "+pids" > "$PROOT/cgroup.subtree_control" 2>/dev/null || true
mkdir -p "$PROOT/cg-1" "$PROOT/cg-2"

COLLECTOR_PID=$(start_collector "$RUNDIR/collector.jsonl")
wait_snapshots "$RUNDIR/collector.jsonl" 2

# Long-lived workers in cg-1 / cg-2.
for i in 1 2; do
    python3 -c '
import os, time
[os.open("/dev/null", os.O_RDONLY) for _ in range(40)]
while True: time.sleep(0.5)
' &
    p=$!
    echo "$p" > "$PROOT/cg-$i/cgroup.procs"
    declare WP_$i=$p
done

# Fork-storm loop: short-lived python procs in the parent cgroup.
(
    end=$(( $(date +%s) + DURATION ))
    while [ "$(date +%s)" -lt "$end" ]; do
        python3 -c '
import os, time
[os.open("/dev/null", os.O_RDONLY) for _ in range(20)]
time.sleep(0.05)
' &
        if [ "$(jobs -rp | wc -l)" -gt 16 ]; then wait -n 2>/dev/null || true; fi
    done
    wait
) &
FL=$!

# Cgroup churn loop: create/destroy ephemeral child cgroups.
(
    end=$(( $(date +%s) + DURATION ))
    n=0
    while [ "$(date +%s)" -lt "$end" ]; do
        n=$((n+1))
        d="$PROOT/eph-$n"
        mkdir "$d" 2>/dev/null || true
        sleep 0.05
        rmdir "$d" 2>/dev/null || true
    done
) &
CL=$!

echo "running ${DURATION}s of fork-storm + cgroup churn..."
wait "$FL" "$CL" 2>/dev/null || true

# Stop the long-lived workers.
kill -KILL ${WP_1:-} ${WP_2:-} 2>/dev/null || true
wait 2>/dev/null || true

sleep 2  # settle

ground_truth "$RUNDIR/truth.json"
collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/observed.json"

echo
echo "=== After ${DURATION}s combined stress + cleanup ==="
compare_truth "$RUNDIR/truth.json" "$RUNDIR/observed.json" 30
RC=$?

python3 - "$RUNDIR/collector.jsonl" <<'PYEOF'
import json, sys
last = None
for line in open(sys.argv[1]):
    if line.strip(): last = line
d = json.loads(last)
print('final health:', d['health'])
print(f"watches: {d['watches']}, total_cgroups: {d['total_cgroups']}")
PYEOF

stop_collector "$COLLECTOR_PID"
COLLECTOR_PID=""

echo
echo "TEST 06b RC=$RC"
exit $RC
