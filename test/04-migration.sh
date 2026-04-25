#!/bin/bash
# 04-migration: a process holds N FDs, then migrates between cgroups.
# Verifies the cgroup_attach_task hook moves the count.
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
. "$DIR/lib.sh"

A="cgfd-test-04a"
B="cgfd-test-04b"
RUNDIR="$RESULTS/04-migration"
mkdir -p "$RUNDIR"

cleanup() {
    [ -n "${TGID:-}" ] && kill -KILL "$TGID" 2>/dev/null || true
    [ -n "${COLLECTOR_PID:-}" ] && stop_collector "$COLLECTOR_PID"
    rmscope "$A"
    rmscope "$B"
}
trap cleanup EXIT

echo "+pids" > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null || true
mkscope "$A"
mkscope "$B"

COLLECTOR_PID=$(start_collector "$RUNDIR/collector.jsonl")
wait_snapshots "$RUNDIR/collector.jsonl" 2

# Worker holds 100 fds and idles.
python3 -c '
import os, time
fds = [os.open("/dev/null", os.O_RDONLY) for _ in range(100)]
print(f"PID={os.getpid()}", flush=True)
while True: time.sleep(1)
' &
TGID=$!

echo "$TGID" > "/sys/fs/cgroup/$A/cgroup.procs"
sleep 1.5

collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/before.json"
A_BEFORE=$(python3 -c "import json; d=json.loads(open('$RUNDIR/before.json').read()); print(d['cgroups'].get('/$A',0))")
B_BEFORE=$(python3 -c "import json; d=json.loads(open('$RUNDIR/before.json').read()); print(d['cgroups'].get('/$B',0))")

# Migrate to B.
echo "$TGID" > "/sys/fs/cgroup/$B/cgroup.procs"
sleep 1.5

collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/after.json"
A_AFTER=$(python3 -c "import json; d=json.loads(open('$RUNDIR/after.json').read()); print(d['cgroups'].get('/$A',0))")
B_AFTER=$(python3 -c "import json; d=json.loads(open('$RUNDIR/after.json').read()); print(d['cgroups'].get('/$B',0))")

echo "before migration: A=$A_BEFORE B=$B_BEFORE"
echo "after  migration: A=$A_AFTER B=$B_AFTER"

kill -KILL "$TGID"; wait "$TGID" 2>/dev/null || true; TGID=""
sleep 1.5

collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/cleanup.json"
A_FIN=$(python3 -c "import json; d=json.loads(open('$RUNDIR/cleanup.json').read()); print(d['cgroups'].get('/$A',0))")
B_FIN=$(python3 -c "import json; d=json.loads(open('$RUNDIR/cleanup.json').read()); print(d['cgroups'].get('/$B',0))")
echo "after  cleanup  : A=$A_FIN B=$B_FIN"

stop_collector "$COLLECTOR_PID"
COLLECTOR_PID=""

# Worker had 100 fds. Tolerance ±10 for FDs Python opens for stdin/stdout/stderr/etc.
ok=1
[ "$A_BEFORE" -lt 95 ] && ok=0
[ "$B_AFTER"  -lt 95 ] && ok=0
[ "$A_AFTER"  -gt 10 ] && ok=0
[ "$B_FIN"    -gt 5  ] && ok=0

if [ $ok -eq 1 ]; then
    echo "TEST 04 PASS"; exit 0
fi
echo "TEST 04 FAIL"; exit 1
