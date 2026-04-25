#!/bin/bash
# Wrapper invoked from the vhs tape: starts the synthetic workload in
# its own cgroup so it stands out in cgfdtop's per-cgroup view, then
# runs cgfdtop in the foreground after a short warmup.
# Run as root on the test VM.
set -uo pipefail

WARMUP="${WARMUP:-8}"
SCOPE="${SCOPE:-fd-leak-demo}"

# systemd-run --scope places the workload bash in its own cgroup, so
# cgfdtop attributes the fluctuations there instead of folding them
# into root.
systemd-run --scope -q -u "${SCOPE}.scope" \
    bash /home/htejun/os/cgfdtop/test/synthetic-workload.sh \
    </dev/null >/dev/null 2>&1 &
WL_PID=$!
trap "kill $WL_PID 2>/dev/null || true; systemctl stop ${SCOPE}.scope 2>/dev/null || true" EXIT

sleep "$WARMUP"
exec /home/htejun/os/cgfdtop/target/release/cgfdtop
