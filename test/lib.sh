# Common helpers for cgfdtop stress tests.
# shellcheck shell=bash

BIN=/home/htejun/os/cgfdtop/target/release/examples/jsonl_dump
RESULTS=/home/htejun/os/cgfdtop/results
PY=python3

mkdir -p "$RESULTS"

# Ground truth: walk /proc/<tgid>/cgroup + /proc/<tgid>/fd and tally
# per-cgroup-path FD counts, restricted to thread-group leaders so
# CLONE_FILES sharing isn't double-counted.
ground_truth() {
    local outfile=${1:-/dev/stdout}
    "$PY" - <<'PYEOF' >"$outfile"
import os, json, sys
from collections import defaultdict
counts = defaultdict(int)
total = 0
for pid_dir in os.listdir('/proc'):
    if not pid_dir.isdigit():
        continue
    try:
        with open(f'/proc/{pid_dir}/status') as f:
            tgid = None
            for line in f:
                if line.startswith('Tgid:'):
                    tgid = int(line.split()[1])
                    break
        if tgid is None or tgid != int(pid_dir):
            continue  # skip non-leader threads
        with open(f'/proc/{pid_dir}/cgroup') as f:
            cg = '/'
            for line in f:
                # cgroup-v2 lines look like "0::/foo/bar"
                if line.startswith('0::'):
                    cg = line.strip().split('::', 1)[1]
                    break
        n = len(os.listdir(f'/proc/{pid_dir}/fd'))
        counts[cg] += n
        total += n
    except (FileNotFoundError, PermissionError, ProcessLookupError):
        continue
out = {'total': total, 'cgroups': dict(counts)}
print(json.dumps(out))
PYEOF
}

# Pull the most-recent collector snapshot (last line of jsonl).
last_snapshot() {
    local f=$1
    tail -1 "$f"
}

# Sum collector snapshot's cg_counts as a single number plus per-cgroup map.
collector_totals() {
    local f=$1
    "$PY" - "$f" <<'PYEOF'
import json, sys
with open(sys.argv[1]) as fh:
    last = None
    for line in fh:
        s = line.strip()
        if s:
            last = s
if not last:
    print(json.dumps({'total': 0, 'cgroups': {}}))
    sys.exit(0)
d = json.loads(last)
out = {'total': d['total_fds'], 'cgroups': {}}
for r in d['rows']:
    p = '/' + r['path'] if r['path'] else '/'
    out['cgroups'][p] = r['count']
print(json.dumps(out))
PYEOF
}

# Compare two JSON {total, cgroups} dicts. Prints diff lines and a
# verdict. Tolerance is absolute FD count.
compare_truth() {
    local truth=$1 collected=$2 tol=${3:-2}
    "$PY" - "$truth" "$collected" "$tol" <<'PYEOF'
import json, sys
truth = json.loads(open(sys.argv[1]).read())
got   = json.loads(open(sys.argv[2]).read())
tol   = int(sys.argv[3])
all_keys = set(truth['cgroups']) | set(got['cgroups'])
diffs = []
for k in sorted(all_keys):
    t = truth['cgroups'].get(k, 0)
    g = got['cgroups'].get(k, 0)
    d = g - t
    if abs(d) > tol:
        diffs.append((k, t, g, d))
print(f"truth_total={truth['total']}  collector_total={got['total']}  delta={got['total']-truth['total']}")
print(f"per-cgroup mismatches > {tol}:")
if not diffs:
    print("  (none)")
else:
    for k, t, g, d in diffs:
        print(f"  {k:60s} truth={t:5d} got={g:5d} delta={d:+d}")
ok = abs(got['total']-truth['total']) <= tol*max(len(all_keys),1) and not diffs
print("VERDICT:", "PASS" if ok else "FAIL")
sys.exit(0 if ok else 1)
PYEOF
}

# Run jsonl_dump in the background, write stderr+log paths.
start_collector() {
    local logfile=$1
    rm -f "$logfile"
    "$BIN" >"$logfile" 2>"${logfile}.err" &
    echo $!
    # give iter + attach time to settle
    sleep 0.5
}

stop_collector() {
    local pid=$1
    kill -TERM "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
}

mkscope() {
    local name=$1
    mkdir -p "/sys/fs/cgroup/$name"
}

rmscope() {
    local name=$1
    rmdir "/sys/fs/cgroup/$name" 2>/dev/null || true
}

# Wait for the collector log to contain at least N snapshots.
wait_snapshots() {
    local f=$1 n=${2:-2}
    local got=0
    for _ in $(seq 1 60); do
        got=$(wc -l < "$f")
        if [ "$got" -ge "$n" ]; then
            return 0
        fi
        sleep 0.5
    done
    echo "WARN: only $got snapshots after 30s" >&2
    return 1
}
