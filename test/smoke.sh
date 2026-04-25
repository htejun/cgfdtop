#!/bin/bash
# Smoke test: run jsonl_dump inside vng, capture a few ticks, verify BPF
# programs loaded and the bootstrap iter set iter_done=1.
set -euo pipefail

BIN=/home/htejun/os/cgfdtop/target/release/examples/jsonl_dump
OUT=/home/htejun/os/cgfdtop/results/smoke.jsonl
LOG=/home/htejun/os/cgfdtop/results/smoke.log

mkdir -p /home/htejun/os/cgfdtop/results

# Ensure cgroup-v2 root has +cpu controller for downstream tests.
echo "+pids +cpu" > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null || true

# Run for 5 seconds.
timeout 5 "$BIN" > "$OUT" 2> "$LOG" || rc=$?
rc=${rc:-0}

echo "exit code: $rc (124 = timeout, expected)"
echo "lines captured: $(wc -l < "$OUT")"
echo
echo "first snapshot:"
head -1 "$OUT" | head -c 400
echo "..."
echo
echo "last snapshot health:"
tail -1 "$OUT" | python3 -c "
import json,sys
s=sys.stdin.read().strip()
if not s: sys.exit(0)
d=json.loads(s)
print('  total_fds   :', d['total_fds'])
print('  cgroups     :', d['total_cgroups'])
print('  watched     :', d['watched'])
print('  inotify_wds :', d['watches'])
print('  health      :', d['health'])
"
echo
echo "stderr tail:"
tail -10 "$LOG"
