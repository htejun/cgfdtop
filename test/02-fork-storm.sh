#!/bin/bash
# 02-fork-storm: spawn many short-lived processes (each forks once and
# inherits parent FDs via dup_fd), then verifies the put_files_struct
# teardown drains things to baseline.
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
. "$DIR/lib.sh"

NAME="cgfd-test-02"
SCOPE="/sys/fs/cgroup/${NAME}"
RUNDIR="$RESULTS/02-fork-storm"
mkdir -p "$RUNDIR"

cleanup() {
    pkill -P $$ 2>/dev/null || true
    [ -n "${COLLECTOR_PID:-}" ] && stop_collector "$COLLECTOR_PID"
    rmscope "$NAME"
}
trap cleanup EXIT

echo "+pids" > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null || true
mkscope "$NAME"

COLLECTOR_PID=$(start_collector "$RUNDIR/collector.jsonl")
wait_snapshots "$RUNDIR/collector.jsonl" 2

# Move ourselves (the bash that will fork) into the test cgroup so all
# children inherit it.
echo "$$" > "$SCOPE/cgroup.procs"

# 500 forks with 30 inherited FDs each. The parent opens 30 FDs first
# so children inherit them via dup_fd; child sleeps briefly, exits.
python3 - <<'PYEOF'
import os, time
fds = [os.open("/dev/null", os.O_RDONLY) for _ in range(30)]
for i in range(500):
    pid = os.fork()
    if pid == 0:
        time.sleep(0.05)
        os._exit(0)
    if i % 50 == 0:
        # reap to keep child table from filling
        try:
            while True:
                os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:
            pass
# wait for all stragglers
while True:
    try:
        os.wait()
    except ChildProcessError:
        break
for f in fds:
    os.close(f)
PYEOF

# Move ourselves back to root before checking, so the test cgroup ends
# empty.
echo "$$" > /sys/fs/cgroup/cgroup.procs
sleep 1.5

ground_truth "$RUNDIR/truth.json"
collector_totals "$RUNDIR/collector.jsonl" > "$RUNDIR/observed.json"

echo "=== After fork-storm of 500 + cleanup ==="
compare_truth "$RUNDIR/truth.json" "$RUNDIR/observed.json" 10
RC=$?

# Inspect health: meta_full / cg_full / neg_at_teardown must be 0.
# underflow can be small under heavy churn — bound it relative to events.
python3 -c "
import json, sys
last = open('$RUNDIR/collector.jsonl').read().strip().split('\n')[-1]
h = json.loads(last)['health']
print('health:', h)
fatal = ('meta_full','cg_full','neg_at_teardown')
ok = all(h[k]==0 for k in fatal) and h['underflow'] <= 0.01 * max(h['dup_fd'], 1)
sys.exit(0 if ok else 1)
"
RH=$?

stop_collector "$COLLECTOR_PID"
COLLECTOR_PID=""

echo "TEST 02 accuracy=$RC health=$RH"
exit $((RC + RH))
