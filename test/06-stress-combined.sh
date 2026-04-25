#!/bin/bash
# 06-stress-combined: continuous fork/exit + fd churn + migration +
# cgroup churn for ~30s, then verify steady state agrees with /proc.
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
. "$DIR/lib.sh"

PARENT="cgfd-test-06"
PROOT="/sys/fs/cgroup/${PARENT}"
RUNDIR="$RESULTS/06-stress-combined"
mkdir -p "$RUNDIR"
DURATION=${DURATION:-30}

cleanup() {
    pkill -P $$ 2>/dev/null || true
    sleep 0.5
    [ -n "${COLLECTOR_PID:-}" ] && stop_collector "$COLLECTOR_PID"
    for d in "${PROOT}"/cg-*; do rmdir "$d" 2>/dev/null || true; done
    rmscope "$PARENT"
}
trap cleanup EXIT

echo "+pids" > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null || true
mkscope "$PARENT"
echo "+pids" > "$PROOT/cgroup.subtree_control" 2>/dev/null || true

# A few persistent child cgroups that we'll migrate through.
for i in 1 2 3 4; do mkdir -p "$PROOT/cg-$i"; done

COLLECTOR_PID=$(start_collector "$RUNDIR/collector.jsonl")
wait_snapshots "$RUNDIR/collector.jsonl" 2

# 1) Fork-storm: keep spawning short-lived processes with FDs.
(
    cd /
    while true; do
        python3 - <<'PYEOF' &
import os, time, random
fds = [os.open('/dev/null', os.O_RDONLY) for _ in range(random.randint(10, 60))]
time.sleep(random.uniform(0.05, 0.5))
PYEOF
        if [ "$(jobs -rp | wc -l)" -gt 32 ]; then wait -n 2>/dev/null || true; fi
    done
) &
FORK_LOOP=$!

# 2) FD churners: long-lived workers in different cgroups.
declare -a WORKER_PIDS=()
for i in 1 2 3 4; do
    python3 -c '
import os, signal, sys, time, random
print(f"PID={os.getpid()}", flush=True)
fds = []
def churn(*_):
    if fds:
        os.close(fds.pop())
    fds.append(os.open("/dev/null", os.O_RDONLY))
signal.signal(signal.SIGUSR1, churn)
fds = [os.open("/dev/null", os.O_RDONLY) for _ in range(50)]
while True: time.sleep(0.5)
' &
    p=$!
    WORKER_PIDS+=("$p")
    echo "$p" > "$PROOT/cg-$i/cgroup.procs"
done

# 3) Migration churner: pick a random worker each tick and move it to a
#    random cg.
(
    while true; do
        idx=$((RANDOM % 4))
        cg=$((1 + RANDOM % 4))
        wp=${WORKER_PIDS[$idx]}
        echo "$wp" > "$PROOT/cg-$cg/cgroup.procs" 2>/dev/null || true
        sleep 0.2
    done
) &
MIG_LOOP=$!

# 4) FD churn signal: send SIGUSR1 to workers periodically.
(
    while true; do
        for wp in "${WORKER_PIDS[@]}"; do
            kill -USR1 "$wp" 2>/dev/null || true
        done
        sleep 0.05
    done
) &
CHURN_LOOP=$!

# 5) Cgroup churn: create + destroy ephemeral child cgroups.
(
    n=0
    while true; do
        n=$((n+1))
        d="$PROOT/eph-$n"
        mkdir "$d" 2>/dev/null || true
        sleep 0.05
        rmdir "$d" 2>/dev/null || true
        sleep 0.05
    done
) &
CG_LOOP=$!

echo "running combined stress for ${DURATION}s..."
sleep "$DURATION"

kill "$FORK_LOOP" "$MIG_LOOP" "$CHURN_LOOP" "$CG_LOOP" 2>/dev/null || true
sleep 0.5

# Stop the long-lived workers.
for p in "${WORKER_PIDS[@]}"; do kill -KILL "$p" 2>/dev/null || true; done
wait 2>/dev/null || true

# Wait for things to settle.
sleep 2

ground_truth "$RUNDIR/truth.json"
collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/observed.json"

echo
echo "=== After ${DURATION}s combined stress + cleanup ==="
compare_truth "$RUNDIR/truth.json" "$RUNDIR/observed.json" 20
RC=$?

# Inspect health from final snapshot.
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
echo "TEST 06 RC=$RC"
exit $RC
