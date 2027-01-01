#!/bin/sh
# Run every private nested.py profile in one engine mode, even after a failure.
# A part like 1/2 runs every second one, so that two computers can share them.
# Needs release builds of wadi-nested with nested-fixture, wadi-panel and the examples.
mode=${1:?usage: nested-suite.sh ipc|embedded [PART/PARTS]}
part=${2:-1/1}
case $part in [1-9]/[1-9]) ;; *) echo "expected a part like 1/2, not $part"; exit 2 ;; esac
failed=
count=0
for profile in input pacing damage xdg clipboard panels bars bars-scaled bars-below bar-popups bar-menus covers locking outputs cursor launch keyboard scale restore canvas scripts crowd setups titles edges corners opacity shadows blur autoreload panel activation windows workspaces maximize mouse drag x11 gtk fullscreen capture media gestures idle; do
    count=$((count + 1))
    [ $((count % ${part#*/})) -eq $((${part%/*} % ${part#*/})) ] || continue
    echo "== $mode $profile"
    timeout -k 5 90 python3 -B scripts/nested.py --mode "$mode" "--$profile" ||
        failed="$failed $profile"
done
[ -z "$failed" ] || { echo "FAILED in $mode:$failed"; exit 1; }
echo "all $mode profiles of part $part passed"
