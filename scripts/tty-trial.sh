#!/bin/bash
# Try Wadi's own compositor in a free console for a short time.
# Usage: scripts/tty-trial.sh [TIME], such as 3m, which is the default.
set -u
root=$(cd "${BASH_SOURCE[0]%/*}/.." && pwd)
wadi=${WADI_BIN:-$root/target/release/wadi-nested}
# Your own configuration if there is one, otherwise a small example.
config=${WADI_CONFIG:-${XDG_CONFIG_HOME:-$HOME/.config}/wadi/init.lua}
if [[ -z ${WADI_CONFIG-} && ! -e $config ]]; then config=$root/examples/tty.lua; fi
log=${WADI_LOG:-${XDG_STATE_HOME:-$HOME/.local/state}/wadi/tty-trial.log}
time=${1:-3m}
if [[ ! $time =~ ^[1-9][0-9]*[sm]?$ ]]; then
    echo "Give a time such as 90s or 3m."
    exit 1
fi

if [[ -n ${WAYLAND_DISPLAY-}${DISPLAY-} ]]; then
    echo "This is inside a desktop. Press Ctrl+Alt+F2, log in there and try again."
    exit 1
fi
# A shell in tmux or over SSH can belong to another login.
console=
for tty in /dev/tty[1-9]*; do
    if [[ /dev/stdin -ef $tty ]]; then console=$tty; fi
done
if [[ -z $console ]]; then
    echo "This is not a text console. Press Ctrl+Alt+F2, log in there and try again."
    exit 1
fi
if [[ ! -x $wadi ]]; then
    echo "Build it first: cargo build --release --locked --features direct-input --bin wadi-nested"
    exit 1
fi
if [[ $log == */* && ! -d ${log%/*} ]]; then mkdir -p "${log%/*}" || exit 1; fi

# Keep one older log for a comparison.
if [[ -e $log ]]; then printf '%s\n' "$(<"$log")" >"$log.old"; fi
# A normal end after the time, and a hard one if Wadi no longer listens.
timeout -k 5 "$time" "$wadi" --tty --config "$config" "${@:2}" </dev/null >"$log" 2>&1
status=$?
if [[ $status == 124 && $(<"$log") == *$'\n'Error:* ]]; then status=1; fi
case $status in
    0) echo "Wadi ended normally." ;;
    124) echo "The time is over. Wadi ended normally." ;;
    137) echo "Wadi was stuck and had to be killed." ;;
    *) echo "Wadi failed with status $status. The last words:"
        tail -n 15 "$log" ;;
esac
case $(<"$log") in
    *"direct display"*" GLES "*) echo "Drawn by the GPU." ;;
    *"direct display"*) echo "Drawn by the CPU, which is slower. The log says why." ;;
esac
echo "Configuration: $config"
echo "Log: $log"
exit "$status"
