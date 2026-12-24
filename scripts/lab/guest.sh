# Run only as the offline lab guest's systemd service.
set -eu
[[ $(</proc/1/comm) == systemd && -e /guest.sh && $(</proc/cmdline) == *wadi.lab=1* ]]
stty -echo
trap 'echo "LAB FAILED $LINENO"' ERR
echo "LAB KERNEL $(uname -r)"
[[ ! -e /previous-boot ]]
echo booted >/previous-boot
sync
for module in virtio_dma_buf virtio-gpu; do
    shopt -s globstar
    insmod /usr/lib/modules/*/kernel/**/"$module".ko.zst
done
for ((i=0; i<100; ++i)); do
    [[ -e /dev/fb0 && -e /dev/vdb ]] && break
    sleep 0.05
done
[[ -e /dev/dri/card0 && $(</sys/block/vdb/ro) == 1 ]]
mount -t ext4 -o ro,noload,nodev,nosuid /dev/vdb /payload
cd /payload
sha256sum -c SHA256SUMS
./wadi --version
echo "LAB ARTIFACT $(sha256sum wadi)"
modetest -M virtio_gpu -c
if [[ -f input.sh ]]; then
    source ./input.sh
fi
if [[ -f direct.sh ]]; then
    source ./direct.sh
fi
export LIBGL_ALWAYS_SOFTWARE=1 EGL_PLATFORM=surfaceless
./pattern
sleep 300 &
child=$!
echo "LAB READY"
while read -r command; do
    case "$command" in
        blank)
            ./pattern blank
            echo "LAB BLANK" ;;
        disconnect)
            # Only the disposable guest's single virtio GPU may be detached.
            [[ $(</sys/class/dmi/id/sys_vendor) == QEMU ]]
            driver=/sys/bus/virtio/drivers/virtio_gpu
            devices=("$driver"/virtio[0-9]*)
            [[ ${#devices[@]} == 1 && -L ${devices[0]} ]]
            echo "${devices[0]##*/}" > "$driver/unbind"
            [[ ! -e /dev/dri/card0 && ! -e /dev/fb0 ]]
            echo "LAB DISPLAY OFFLINE" ;;
        recover)
            kill "$child"
            wait "$child" || [[ $? == 143 ]]
            echo "LAB EXITED" ;;
        *) exit 1 ;;
    esac
done
