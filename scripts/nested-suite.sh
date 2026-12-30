#!/bin/sh
# Run every private nested.py profile in one engine mode, even after a failure.
# Needs release builds of wadi-nested with nested-fixture, wadi-panel and the examples.
mode=${1:?usage: nested-suite.sh ipc|embedded}
failed=
for profile in input pacing damage xdg clipboard panels bars bars-scaled bars-below bar-popups bar-menus covers locking outputs cursor launch keyboard scale restore setups titles edges corners opacity shadows blur autoreload panel activation windows workspaces maximize mouse drag x11 fullscreen capture media gestures idle; do
    echo "== $mode $profile"
    timeout -k 5 90 python3 -B scripts/nested.py --mode "$mode" "--$profile" ||
        failed="$failed $profile"
done
[ -z "$failed" ] || { echo "FAILED in $mode:$failed"; exit 1; }
echo "all $mode profiles passed"
