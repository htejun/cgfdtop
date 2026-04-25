#!/bin/bash
# 05-empty-cg: an empty cgroup at startup. Then a task migrates in
# (creates the cg_counts entry on first event), then exits.
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
. "$DIR/lib.sh"

NAME="cgfd-test-05"
SCOPE="/sys/fs/cgroup/${NAME}"
RUNDIR="$RESULTS/05-empty-cg"
mkdir -p "$RUNDIR"

cleanup() {
    [ -n "${TGID:-}" ] && kill -KILL "$TGID" 2>/dev/null || true
    [ -n "${COLLECTOR_PID:-}" ] && stop_collector "$COLLECTOR_PID"
    rmscope "$NAME"
}
trap cleanup EXIT

echo "+pids" > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null || true
mkscope "$NAME"

# Cgroup exists, empty. Start collector — iter never visits this cg.
COLLECTOR_PID=$(start_collector "$RUNDIR/collector.jsonl")
wait_snapshots "$RUNDIR/collector.jsonl" 2

# Verify cg appears in the snapshot with count 0 (via inotify discovery).
collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/empty.json"
EMPTY_C=$(python3 -c "import json; d=json.loads(open('$RUNDIR/empty.json').read()); print(d['cgroups'].get('/$NAME','MISSING'))")
echo "empty cgroup count visible: $EMPTY_C  (want 0)"

# Now move a worker in and observe count grow.
python3 -c '
import os, time
fds = [os.open("/dev/null", os.O_RDONLY) for _ in range(50)]
print(f"PID={os.getpid()}", flush=True)
while True: time.sleep(1)
' &
TGID=$!
echo "$TGID" > "$SCOPE/cgroup.procs"
sleep 1.5

collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/populated.json"
POP_C=$(python3 -c "import json; d=json.loads(open('$RUNDIR/populated.json').read()); print(d['cgroups'].get('/$NAME',0))")
echo "after worker migrated in: $POP_C  (want >= 50)"

kill -KILL "$TGID"; wait "$TGID" 2>/dev/null || true; TGID=""
sleep 1.5

collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/cleared.json"
CLR_C=$(python3 -c "import json; d=json.loads(open('$RUNDIR/cleared.json').read()); print(d['cgroups'].get('/$NAME',0))")
echo "after worker exited      : $CLR_C  (want 0)"

stop_collector "$COLLECTOR_PID"
COLLECTOR_PID=""

ok=1
[ "$EMPTY_C" != "0" ] && ok=0
[ "$POP_C" -lt 50 ] && ok=0
[ "$CLR_C" -gt 5  ] && ok=0
if [ $ok -eq 1 ]; then echo "TEST 05 PASS"; exit 0; fi
echo "TEST 05 FAIL"; exit 1
