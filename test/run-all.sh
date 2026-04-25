#!/bin/bash
# Master test runner — invoked once inside vng.
set -uo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$DIR/../results"
LOG="$DIR/../results/run-all.log"
: > "$LOG"

run() {
    local name=$1; shift
    echo
    echo "===================================================================="
    echo " RUN: $name"
    echo "===================================================================="
    if "$DIR/$name" 2>&1 | tee -a "$LOG"; then
        echo "[$name] PASS" | tee -a "$LOG"
        echo OK
    else
        echo "[$name] FAIL" | tee -a "$LOG"
        echo FAIL
    fi
}

declare -a results=()
for t in 01-fd-churn.sh 02-fork-storm.sh 03-cgroup-churn.sh 04-migration.sh 05-empty-cg.sh 06b-stress-simple.sh; do
    rc=$(run "$t")
    results+=("$t: $rc")
done

echo
echo "===================================================================="
echo " SUMMARY"
echo "===================================================================="
for r in "${results[@]}"; do echo "  $r"; done | tee -a "$LOG"
