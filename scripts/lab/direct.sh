# Sourced by the guest's serial service after verifying the read-only payload.
mkfifo /run/control /run/client
renderer=auto
if [[ -f renderer ]]; then read -r renderer <renderer; fi
exec 3<>/run/control 4<>/run/client

wait_for() {
    local log=$1 expected=$2 pid=$3
    for ((attempt=0; attempt<200; ++attempt)); do
        if [[ -e $log && $(<"$log") == *"$expected"* ]]; then return; fi
        kill -0 "$pid" || break
        sleep .025
    done
    echo "LAB FAILED missing $expected in $log"
    if [[ -f $log ]]; then echo "$(<"$log")"; fi
    return 1
}

for launch in 1 2; do
    echo "LAB START $launch"
    read -r action
    [[ $action == start ]]
    ./wadi-direct --virtual-lab --renderer="$renderer" <&3 >/run/host-$launch.log &
    host=$!
    wait_for /run/host-$launch.log 'flip callbacks=0' "$host"
    read -r address </run/host-$launch.log
    socket=${address#WAYLAND_DISPLAY=}
    [[ -S $socket ]]
    if ./wadi-direct --virtual-lab --renderer="$renderer" </dev/null; then
        echo "LAB FAILED second master"
        exit 1
    fi
    echo "LAB BUSY REJECTED"
    WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-xdg --frame <&4 >/run/client-$launch.log &
    client=$!
    wait_for /run/client-$launch.log frame "$client"
    echo "LAB BLUE $launch"
    read -r action
    [[ $action == repaint ]]
    echo repaint >&4
    wait_for /run/client-$launch.log $'frame\nframe' "$client"
    echo "LAB PURPLE $launch"
    read -r action
    [[ $action == unmap ]]
    echo unmap >&4
    echo "LAB UNMAPPED $launch"
    read -r action
    [[ $action == map ]]
    echo map >&4
    wait_for /run/client-$launch.log $'frame\nconfigured\nframe' "$client"
    echo "LAB REMAPPED $launch"
    read -r action
    [[ $action == close ]]
    echo close-parent >&4
    wait "$client"
    echo "LAB CLOSED $launch"
    read -r action
    [[ $action == quit ]]
    printf q >&3
    wait "$host"
    [[ ! -e ${socket%/*} ]]
    echo "$(< /run/host-$launch.log)"
    echo "LAB RELEASED $launch"
    read -r action
    [[ $action == next ]]
done
exec 3>&- 4>&-
