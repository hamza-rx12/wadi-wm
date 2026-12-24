# Sourced only by the isolated VM service after payload verification.
/usr/lib/systemd/systemd-udevd --daemon
insmod /usr/lib/modules/*/kernel/drivers/virtio/virtio_input.ko.zst
udevadm settle --timeout=5
mkfifo /run/seat /run/app{1,2,3}
exec 5<>/run/seat 6<>/run/app1 7<>/run/app2 8<>/run/app3
./wadi-nested --virtual-input <&5 >/run/host 2>&1 &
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
        snapshot)
            echo "HOST"
            echo "$(< /run/host)"
            for id in 1 2 3; do
                echo "APP $id"
                echo "$(<"/run/log$id")"
            done ;;
        pause) printf p >&5 ;;
        resume) printf r >&5 ;;
        detach-keyboard|detach-tablet)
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
        fail-worker)
            read -r worker extra < <(echo "$(<"/proc/$host/task/$host/children")")
            [[ -z $extra && $worker =~ ^[1-9][0-9]*$ && $(<"/proc/$worker/comm") == wadi-nested ]]
            kill -KILL "$worker" ;;
        quit) break ;;
        *) echo "LAB FAILED invalid seat command"; exit 1 ;;
    esac
    echo "LAB ACK"
done
for id in 1 2 3; do
    echo close-parent >"/run/app$id"
    wait "${apps[$id]}"
done
printf q >&5
wait "$host"
[[ ! -e ${socket%/*} ]]
exec 5>&- 6>&- 7>&- 8>&-
echo "LAB INPUT EXIT"
