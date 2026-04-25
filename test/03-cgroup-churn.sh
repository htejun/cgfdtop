#!/bin/bash
# 03-cgroup-churn: create/destroy many cgroups, verify they appear and
# are reaped without leaks. Stresses inotify recursive watcher.
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
. "$DIR/lib.sh"

PARENT="cgfd-test-03"
PROOT="/sys/fs/cgroup/${PARENT}"
RUNDIR="$RESULTS/03-cgroup-churn"
mkdir -p "$RUNDIR"

cleanup() {
    [ -n "${COLLECTOR_PID:-}" ] && stop_collector "$COLLECTOR_PID"
    for d in "${PROOT}"/cg-*; do rmdir "$d" 2>/dev/null || true; done
    rmscope "$PARENT"
}
trap cleanup EXIT

echo "+pids" > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null || true
mkscope "$PARENT"
echo "+pids" > "$PROOT/cgroup.subtree_control" 2>/dev/null || true

COLLECTOR_PID=$(start_collector "$RUNDIR/collector.jsonl")
wait_snapshots "$RUNDIR/collector.jsonl" 2

# Create 100 child cgroups. Briefly populate each with a sleep so the
# kernel actually exercises the cgroup fully. Then destroy.
declare -a PIDS=()
for i in $(seq 1 100); do
    d="${PROOT}/cg-${i}"
    mkdir "$d"
    sleep 0.001 < /dev/null &
    p=$!
    echo "$p" > "$d/cgroup.procs" 2>/dev/null || true
    PIDS+=("$p:$d")
done

# Wait sleeps to finish.
for entry in "${PIDS[@]}"; do
    p=${entry%:*}
    wait "$p" 2>/dev/null || true
done

sleep 1.5  # let inotify catch up before snapshot

# Snapshot when 100 cgroups exist.
collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/before-rmdir.json"
N_BEFORE=$(python3 -c "import json; d=json.loads(open('$RUNDIR/before-rmdir.json').read()); print(len([k for k in d['cgroups'] if k.startswith('/$PARENT/')]))")

# Destroy all child cgroups.
for i in $(seq 1 100); do
    rmdir "${PROOT}/cg-${i}"
done

sleep 2  # inotify + reap tick

collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/after-rmdir.json"
N_AFTER=$(python3 -c "import json; d=json.loads(open('$RUNDIR/after-rmdir.json').read()); print(len([k for k in d['cgroups'] if k.startswith('/$PARENT/')]))")

echo "child cgroups in collector before rmdir: $N_BEFORE / 100"
echo "child cgroups in collector after  rmdir: $N_AFTER  (should be 0)"

# Inotify watch count
WATCHES=$(python3 -c "import json; print(json.loads(open('$RUNDIR/collector.jsonl').read().strip().split('\n')[-1])['watches'])")
echo "current inotify watches: $WATCHES"

stop_collector "$COLLECTOR_PID"
COLLECTOR_PID=""

if [ "$N_BEFORE" -ge 95 ] && [ "$N_AFTER" -le 5 ]; then
    echo "TEST 03 PASS"
    exit 0
fi
echo "TEST 03 FAIL"
exit 1
