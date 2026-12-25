#!/bin/bash
# Stands in for wadi-helper, so a test decides what the bus would say.
# Standard input is the socket of the host. tests/helper.rs checks the real one.
exec 3<&0
echo start >>/tmp/helper
self=$$
(
    while read -r -N 1 byte <&3; do echo "heard $byte" >>/tmp/helper; done
    echo end >>/tmp/helper
    # Slow enough for a reload to want a helper again before this one is gone.
    sleep .8
    kill "$self"
) &
while read -r word <&9; do
    case "$word" in
        crash) echo crash >>/tmp/helper; exit 1 ;;
        *) printf %s "$word" >&3; echo "said $word" >>/tmp/helper ;;
    esac
done 9</run/helper-in
