# Sourced only by the isolated VM service after payload verification.
/usr/lib/systemd/systemd-udevd --daemon
insmod /usr/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst
udevadm settle --timeout=5
mkfifo /run/seat /run/app{1,2,3}
exec 5<>/run/seat 6<>/run/app1 7<>/run/app2 8<>/run/app3
mode=ipc
if [[ -f mode ]]; then read -r mode <mode; fi
[[ $mode == ipc || $mode == embedded ]]
renderer=auto
if [[ -f renderer ]]; then read -r renderer <renderer; fi
./wadi-nested --virtual-input --renderer="$renderer" --wm-mode="$mode" <&5 >/run/host 2>&1 &
host=$!
wait_log() {
    local file=$1 marker=$2 attempt
    for ((attempt=0; attempt<250; attempt++)); do
        if [[ -e $file && $(<"$file") == *"$marker"* ]]; then return; fi
        kill -0 "$host" || break
        sleep .02
    done
    echo "$(< /run/host)"
    echo "LAB FAILED waiting for $marker"
    return 1
}
wait_log /run/host WAYLAND_DISPLAY=
while read -r line; do
    if [[ $line == WAYLAND_DISPLAY=* ]]; then socket=${line#*=}; break; fi
done </run/host
for id in 1 2 3; do
    WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-xdg --seat <"/run/app$id" >"/run/log$id" &
    apps[$id]=$!
    wait_log "/run/log$id" configured
done
echo "LAB INPUT READY"
while read -r action; do
    case "$action" in
        extra)
            mkfifo /run/app4
            exec 9<>/run/app4
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-xdg --seat <&9 >/run/log4 &
            apps[4]=$!
            wait_log /run/log4 configured ;;
        hold-flips) printf d >&5 ;;
        release-flips) printf c >&5 ;;
        inspect) printf s >&5 ;;
        look)
            # Only the new report. A snapshot repeats the whole history.
            before=$(</run/host)
            printf s >&5
            for ((attempt=0; attempt<200; attempt++)); do
                sleep .005
                report=$(</run/host)
                report=${report:${#before}}
                if [[ $report == *inspected* ]]; then break; fi
            done
            echo "$report" ;;
        fullscreen) echo fullscreen >&8 ;;
        normal) echo restore >&8 ;;
        # Only the hovered client holds a serial that may set the cursor.
        cursor-red|cursor-hide|cursor-text|cursor-dense)
            for fd in 6 7 8; do echo "$action" >&"$fd"; done ;;
        animate) echo animate >&8 ;;
        gpu)
            mkfifo /run/app4
            exec 9<>/run/app4
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" \
                ./test-dmabuf /dev/dri/renderD128 <&9 >/run/log4 &
            apps[4]=$!
            wait_log /run/log4 painted ;;
        gpu-absent)
            if WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" \
                ./test-dmabuf /dev/dri/renderD128 </dev/null >/run/log5 2>&1 ||
                [[ $(</run/log5) != *NotPresent* ]]; then
                echo "$(</run/log5)"
                echo "LAB FAILED GPU buffers offered without a GPU"
                exit 1
            fi ;;
        gpu-broken)
            if { sleep .3; echo fake; sleep .3; echo fake-now; sleep 1; } |
                WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" \
                ./test-dmabuf /dev/dri/renderD128 >/run/log5 2>/dev/null ||
                [[ $(</run/log5) != *refused* ]]; then
                echo "LAB FAILED invalid GPU buffer accepted"
                exit 1
            fi ;;
        gpu-*) echo "${action#gpu-}" >&9 ;;
        close3) echo close-parent >&8 ;;
        repaint) echo repaint-frame >&9 ;;
        resources)
            for pid in "$host" $(<"/proc/$host/task/$host/children"); do
                fds=(/proc/"$pid"/fd/*)
                read -ra stat <"/proc/$pid/stat"
                echo "SAMPLE $pid ${#fds[@]} $((stat[13]+stat[14])) ${stat[23]}"
            done ;;
        snapshot)
            echo "HOST"
            echo "$(< /run/host)"
            for id in "${!apps[@]}"; do
                echo "APP $id"
                echo "$(<"/run/log$id")"
            done ;;
        pause) printf p >&5 ;;
        resume) printf r >&5 ;;
        detach-keyboard|detach-tablet|detach-mouse)
            device=
            for node in /sys/class/input/event*; do
                name=$(<"$node/device/name")
                if [[ ${name,,} == "qemu virtio ${action#detach-}" ]]; then
                    path=$(cd "$node/device/device" && pwd -P)
                    device=${path##*/}
                fi
            done
            [[ $device =~ ^virtio[0-9]+$ && -L /sys/bus/virtio/drivers/virtio_input/$device ]]
            echo "$device" >/sys/bus/virtio/drivers/virtio_input/unbind ;;
        attach)
            echo "$device" >/sys/bus/virtio/drivers/virtio_input/bind
            udevadm settle --timeout=5 ;;
        fail-worker|hold-worker|release-worker)
            read -r worker extra < <(echo "$(<"/proc/$host/task/$host/children")")
            [[ -z $extra && $worker =~ ^[1-9][0-9]*$ && $(<"/proc/$worker/comm") == wadi-nested ]]
            case "$action" in
                hold-worker) kill -STOP "$worker" ;;
                release-worker) kill -CONT "$worker" ;;
                fail-worker) kill -KILL "$worker" ;;
            esac ;;
        quit) break ;;
        *) echo "LAB FAILED invalid seat command"; exit 1 ;;
    esac
    echo "LAB ACK"
done
for id in "${!apps[@]}"; do
    echo close-parent >"/run/app$id"
    wait "${apps[$id]}"
done
printf q >&5
wait "$host"
[[ ! -e ${socket%/*} ]]
exec 5>&- 6>&- 7>&- 8>&-
echo "LAB INPUT EXIT"
