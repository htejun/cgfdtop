#!/bin/bash
set -uo pipefail
BIN=/home/htejun/os/cgfdtop/target/release/examples/jsonl_dump

# Clear ftrace, enable trace_pipe.
echo > /sys/kernel/tracing/trace 2>/dev/null || true
echo 1 > /sys/kernel/tracing/tracing_on 2>/dev/null || true

"$BIN" > /tmp/coll.jsonl 2>/tmp/coll.err &
CP=$!
sleep 1.5

# Spawn a fork that opens 20 fds.
python3 -c '
import os, time
[os.open("/dev/null", os.O_RDONLY) for _ in range(20)]
time.sleep(2)
' &
WP=$!
wait "$WP" 2>/dev/null || true
sleep 1

kill -TERM $CP 2>/dev/null || true
wait $CP 2>/dev/null || true

echo "=== final health ==="
tail -1 /tmp/coll.jsonl | python3 -c "
import json,sys
d=json.loads(sys.stdin.read())
print(d['health'])
"

echo
echo "=== ftrace lines (any) ==="
wc -l /sys/kernel/tracing/trace 2>/dev/null
echo "=== ftrace last 50 ==="
tail -50 /sys/kernel/tracing/trace 2>/dev/null

echo
echo "=== verify put_files_struct in /proc/kallsyms ==="
grep ' put_files_struct\| __pfx_put_files_struct\b' /proc/kallsyms | head -5

echo
echo "=== bpf prog list ==="
bpftool prog list 2>/dev/null | grep -E 'fentry_put|fexit_dup' || echo "(none)"
