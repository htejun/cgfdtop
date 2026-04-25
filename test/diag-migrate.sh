#!/bin/bash
# Diagnostic: where do FDs go during migration?
set -uo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
. "$DIR/lib.sh"

NAME="diag-mig"
SCOPE="/sys/fs/cgroup/${NAME}"
echo "+pids" > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null || true
mkscope "$NAME"
trap 'rmscope "$NAME"; pkill -KILL -P $$ 2>/dev/null || true' EXIT

# Fast collector for per-tick visibility.
COLL_LOG=/tmp/diag-mig.jsonl
"$BIN" > "$COLL_LOG" 2>/tmp/diag-mig.err &
COL=$!
sleep 2.5  # wait for BPF attach + first tick (~1Hz default)
echo "collector log size: $(wc -l < "$COLL_LOG")"
echo "collector err: $(head -5 /tmp/diag-mig.err 2>/dev/null || true)"
echo "first snapshot keys: $(head -1 "$COLL_LOG" | head -c 200 || echo NONE)"

# Capture state BEFORE any worker.
echo "--- (1) baseline before worker ---"
collector_totals "$COLL_LOG" | python3 -c "
import json,sys
d=json.loads(sys.stdin.read())
for p,c in sorted(d['cgroups'].items(), key=lambda x:-x[1])[:5]:
    print(f'  {p:50s}  {c}')
print(f'  total={d[\"total\"]}')
"

# Spawn worker in root cgroup.
python3 -c '
import os, time
fds = [os.open("/dev/null", os.O_RDONLY) for _ in range(200)]
pid = os.getpid()
n = len(os.listdir(f"/proc/{pid}/fd"))
print(f"PID={pid} fds_open={n}", flush=True)
while True: time.sleep(1)
' &
TGID=$!
sleep 1.5

echo
echo "--- (2) worker (pid=$TGID) in root, fds opened ---"
echo "  /proc/$TGID/fd count: $(ls /proc/$TGID/fd | wc -l)"
collector_totals "$COLL_LOG" | python3 -c "
import json,sys
d=json.loads(sys.stdin.read())
for p,c in sorted(d['cgroups'].items(), key=lambda x:-x[1])[:5]:
    print(f'  {p:50s}  {c}')
print(f'  total={d[\"total\"]}')
"

# Migrate worker to test cgroup.
echo "$TGID" > "$SCOPE/cgroup.procs"
sleep 1.5

echo
echo "--- (3) worker migrated to /$NAME ---"
echo "  /proc/$TGID/fd count: $(ls /proc/$TGID/fd | wc -l)"
collector_totals "$COLL_LOG" | python3 -c "
import json,sys
d=json.loads(sys.stdin.read())
for p,c in sorted(d['cgroups'].items(), key=lambda x:-x[1])[:5]:
    print(f'  {p:50s}  {c}')
print(f'  total={d[\"total\"]}')
"

# Check ground truth.
echo
echo "--- ground truth (proc walk) ---"
ground_truth | python3 -c "
import json,sys
d=json.loads(sys.stdin.read())
for p,c in sorted(d['cgroups'].items(), key=lambda x:-x[1])[:5]:
    print(f'  {p:50s}  {c}')
print(f'  total={d[\"total\"]}')
"

kill -KILL "$TGID" 2>/dev/null || true
wait "$TGID" 2>/dev/null || true
sleep 1.0

echo
echo "--- (4) after worker exit ---"
collector_totals "$COLL_LOG" | python3 -c "
import json,sys
d=json.loads(sys.stdin.read())
for p,c in sorted(d['cgroups'].items(), key=lambda x:-x[1])[:5]:
    print(f'  {p:50s}  {c}')
print(f'  total={d[\"total\"]}')
"

# Final health.
echo
echo "--- final health ---"
tail -1 "$COLL_LOG" | python3 -c "
import json,sys
d=json.loads(sys.stdin.read())
print('  ', d['health'])
"

kill -TERM $COL 2>/dev/null || true
wait $COL 2>/dev/null || true
