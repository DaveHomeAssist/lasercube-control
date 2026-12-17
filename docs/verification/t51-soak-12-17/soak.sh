#!/bin/bash
# 20 runs of cargo test + UI acceptance with every CPU kept busy.
cd /home/claude/lasercube-control
N=$(nproc)
HOGS=""; for i in $(seq 1 $N); do nice -n 19 bash -c "while :; do :; done" & HOGS="$HOGS $!"; done
pass=0; fail=0
for r in $(seq 1 20); do
  out=$(cargo test 2>&1); ui=$(LC_PORT=28765 LC_OSC_PORT=29000 timeout 400 node scripts/ui_acceptance.js 2>&1)
  ct=$(echo "$out" | grep '^test result' | sed 's/test result: //; s/;.*//' | tr '\n' ' ')
  uit=$(echo "$ui" | tail -1)
  if echo "$out" | grep -q "test result: FAILED\|error\[" || ! echo "$ui" | grep -qx "98/98 UI checks passed"; then
    fail=$((fail+1)); echo "run $r FAIL: cargo [$ct] ui [$uit]"; echo "$out" | grep -E "panicked" -A1 | head -4; echo "$ui" | grep -E "^FAIL|Error" | head -4
  else pass=$((pass+1)); echo "run $r ok: cargo [$ct] ui [$uit]"; fi
done
kill $HOGS
echo "SOAK DONE: $pass passed, $fail failed (20 runs, $N nice-19 CPU hogs, load avg $(cut -d" " -f1 /proc/loadavg))"
