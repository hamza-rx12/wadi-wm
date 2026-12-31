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
lost=
# A link in the read-only payload. Without its target, defaults apply.
export XDG_CONFIG_HOME=/payload/config
if [[ -e wadi-helper ]]; then
    mkfifo -m 666 /run/helper-in
    exec 16<>/run/helper-in
fi
if [[ -e lid ]]; then
    # Closed before the host starts.
    insmod uinput.ko.zst
    mkfifo /run/lid-in
    exec 17<>/run/lid-in
    ./lid <&17 >/run/lid 2>&1 &
    while [[ $(</run/lid) != *ready* ]]; do sleep .02; done
    echo 1 >&17
    udevadm settle --timeout=5
fi
place=(--seat)
if [[ -e tty-trial.sh ]]; then
    : >/run/tty.lua
    place=(--tty --config /run/tty.lua)
fi
# Run the trial script as an ordinary user, with the time and the program.
trial() {
    if [[ -d login ]]; then
        login "WADI_LOG=/tmp/trial WADI_CONFIG=/run/tty.lua WADI_BIN=$2 PATH=/payload:/usr/bin exec bash ./tty-trial.sh $1 --renderer=$renderer --wm-mode=$mode"
        login_over
        log=$(</run/host)
        echo "${log##*LOGIN }"
        echo "$(</tmp/trial)"
        return
    fi
    HOME=/tmp WADI_LOG=/tmp/trial WADI_CONFIG=/run/tty.lua WADI_BIN=$2 PATH=/payload:$PATH \
        setpriv --reuid=1000 --regid=1000 --clear-groups --bounding-set=-all \
        bash ./tty-trial.sh "$1" --renderer="$renderer" --wm-mode="$mode" </dev/tty1 || true
    echo "$(</tmp/trial)"
}
seated() {
    HOME=/tmp WADI_NESTED_PATIENCE=20 exec setpriv --reuid=1000 --regid=1000 --clear-groups --bounding-set=-all \
        ./wadi-nested "${place[@]}" --renderer="$renderer" --wm-mode="$mode"
}
start_manager() {
    # It says when it listens. The socket of a killed one stays behind.
    [[ -p /run/ready ]] || mkfifo /run/ready
    exec 20<>/run/ready
    seatd -u wadi -n 20 >/run/seatd 2>&1 &
    manager=$!
    read -rt 5 -u 20
    exec 20>&-
}
if [[ -f seat ]]; then
    # The kernel ignores Ctrl+Alt+F2 while nothing holds that console. Logins
    # would, but this guest has none.
    exec 12<>/dev/tty2 13<>/dev/tty3
    # The seat manager is root. Wadi is an ordinary user without capabilities.
    if [[ -d login ]]; then
        source ./login.sh
        start_login
        login "WADI_NESTED_PATIENCE=20 exec ./wadi-nested ${place[*]} --renderer=$renderer --wm-mode=$mode"
    else
        start_manager
        seated <&5 >/run/host 2>&1 &
        host=$!
    fi
else
    WADI_NESTED_PATIENCE=20 ./wadi-nested --virtual-input --renderer="$renderer" --wm-mode="$mode" <&5 >/run/host 2>&1 &
    host=$!
fi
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
if [[ -f seat ]]; then
    # An ordinary login may set an alarm that wakes the computer, CAP_WAKE_ALARM.
    capability=0000000000000000
    if [[ -d login ]]; then capability=0000000800000000; fi
    status=$(<"/proc/$host/status")
    [[ $status == *$'Uid:\t1000\t1000\t1000\t1000'* && $status == *$'CapEff:\t'"$capability"* ]]
    echo "LAB UNPRIVILEGED"
fi
echo "LAB INPUT READY"
while read -r action; do
    case "$action" in
        extra)
            mkfifo /run/app4
            exec 9<>/run/app4
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-xdg --seat <&9 >/run/log4 &
            apps[4]=$!
            wait_log /run/log4 configured ;;
        idle)
            mkfifo /run/idle-in
            exec 14<>/run/idle-in
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-xdg --idle 500 \
                <&14 >/run/idle 2>&1 &
            wait_log /run/idle configured ;;
        idle-inhibit|idle-release) echo "${action#idle-}" >&14 ;;
        idle-log) echo "$(</run/idle)" ;;
        power)
            [[ -e /run/power-in ]] || mkfifo /run/power-in
            exec 15<>/run/power-in
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-power <&15 >/run/power 2>&1 &
            power=$!
            wait_log /run/power ready ;;
        drag-on)
            mkfifo /run/drag-in
            exec 18<>/run/drag-in
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-drag c814c8 3 <&18 >/run/drag 2>&1 &
            drag=$!
            wait_log /run/drag painted ;;
        drag-log) echo "$(</run/drag)" ;;
        drag-off) kill "$drag"; wait "$drag" || true ;;
        # drag-icon_40_30_00c8c8
        drag-*) action=${action#drag-}; echo "${action//_/ }" >&18 ;;
        bar-on)
            mkfifo /run/bar-in
            exec 19<>/run/bar-in
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-bar <&19 >/run/bar 2>&1 &
            bar=$!
            wait_log /run/bar ready ;;
        bar-kill) kill -KILL "$bar"; wait "$bar" || true ;;
        bar-blur)
            echo "local w = require('wadi')
                w.appearance { focused_opacity = 0.8, inactive_opacity = 0.5, blur_size = 20 }" >/run/init.lua ;;
        # Both bars change all the time, and every window once in between.
        bar-busy)
            before=$(</run/bar)
            echo "race left right 24" >&19
            sleep ".03$((RANDOM % 10))"
            for fd in 6 7 8; do echo blink >&"$fd"; done
            for ((attempt=0; attempt<200; attempt++)); do
                after=$(</run/bar)
                if [[ ${after:${#before}} == *processed* ]]; then break; fi
                sleep .02
            done ;;
        # bar-fill_left_ff00c8c8
        bar-*)
            action=${action#bar-}
            before=$(</run/bar)
            echo "${action//_/ }" >&19
            for ((attempt=0; attempt<200; attempt++)); do
                after=$(</run/bar)
                if [[ ${after:${#before}} == *processed* ]]; then break; fi
                sleep .02
            done
            [[ ${after:${#before}} == *processed* ]] ;;
        list-on)
            mkfifo /run/list-in
            exec 21<>/run/list-in
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-windows <&21 >/run/list 2>&1 &
            wait_log /run/list ready ;;
        # list-activate_a1 prints what the list said since.
        list-*)
            action=${action#list-}
            before=$(</run/list)
            echo "${action//_/ }" >&21
            for ((attempt=0; attempt<200; attempt++)); do
                after=$(</run/list)
                if [[ ${after:${#before}} == *processed* ]]; then break; fi
                sleep .02
            done
            echo "${after:${#before}}"
            [[ ${after:${#before}} == *processed* ]] ;;
        power-log) echo "$(</run/power)" ;;
        power-end) kill "$power"; wait "$power" || true ;;
        power-*) action=${action#power-}; echo "${action/-/ }" >&15 ;;
        lit)
            for port in /sys/class/drm/card0-*; do
                echo "LIT ${port##*/} $(<"$port/enabled") $(<"$port/dpms")"
            done ;;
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
        scale-client)
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-scale >/run/log4 2>&1 &
            apps[4]=$!
            wait_log /run/log4 ready ;;
        scale-stop) kill "${apps[4]}"; wait "${apps[4]}" || true; unset "apps[4]" ;;
        scale-mixed)
            echo "local w = require('wadi')
                w.output('Virtual-1', {scale=1.6}) w.output('Virtual-2', {scale=1.25})" >/run/init.lua ;;
        scale-round)
            echo "local w = require('wadi')
                w.appearance { corner_radius = 20 }
                w.output('Virtual-1', {scale=1.6}) w.output('Virtual-2', {scale=1.25})" >/run/init.lua ;;
        scale-faded)
            echo "local w = require('wadi')
                w.appearance { focused_opacity = 0.8, inactive_opacity = 0.5, blur_size = 20 }
                w.output('Virtual-1', {scale=1.6}) w.output('Virtual-2', {scale=1.25})" >/run/init.lua ;;
        scale-shaded)
            echo "local w = require('wadi')
                w.appearance { shadow_size = 24, shadow_opacity = 1 }
                w.output('Virtual-1', {scale=1.6}) w.output('Virtual-2', {scale=1.25})" >/run/init.lua ;;
        scale-default) : >/run/init.lua ;;
        media-keys)
            echo "local w = require('wadi')
                w.bind('XF86AudioRaiseVolume', {'sh', '-c', 'echo up >>/tmp/media'}, {repeating=true, locked=true})
                w.bind('XF86AudioMute', {'sh', '-c', 'echo mute >>/tmp/media'})" >/run/init.lua ;;
        # away-LOCK-DARK-PROGRAM, with the times in seconds or false.
        away-end) echo >&10 ;;
        away-kill) kill -KILL "$(</tmp/away-pid)" ;;
        away-break) echo yes >/tmp/away-broken ;;
        away-repair) : >/tmp/away-broken ;;
        away-log) if [[ -e /tmp/away ]]; then echo "$(</tmp/away)"; fi ;;
        away-*)
            read -ra away <<<"${action//-/ }"
            if [[ ! -e /run/lock-in ]]; then
                mkfifo -m 666 /run/lock-in
                exec 10<>/run/lock-in
                # Without a controller, a program reads its orders from here.
                echo 'echo start >>/tmp/away
                    if [ -s /tmp/away-broken ]; then exit 1; fi
                    echo $$ >/tmp/away-pid
                    export WLR_BACKENDS=headless WADI_TEST_SOCKET="$WAYLAND_DISPLAY"
                    exec /payload/test-shell lock probe </run/lock-in' >/run/away-lock
            fi
            echo "local w = require('wadi')
                w.idle { lock=${away[1]}, displays_off=false, displays_off_locked=${away[2]} }
                w.lock_screen { program={'${away[3]}', '/run/away-lock'} }
                w.on_idle(3, {'sh', '-c', 'echo idle >>/tmp/away'})
                w.bind('F1', w.lock)
                w.bind('F2', w.displays_off, {locked=true})
                w.bind('F3', function() w.lock() end)" >/run/init.lua ;;
        helper-log) if [[ -e /tmp/helper ]]; then echo "$(</tmp/helper)"; fi ;;
        # One letter for the host, or an order for the stand-in.
        helper-*) echo "${action#helper-}" >&16 ;;
        sleep-*)
            # The action away has written the lock program before.
            echo "local w = require('wadi')
                w.idle { lock=false, displays_off=false, displays_off_locked=false }" >/run/init.lua
            case "$action" in
                sleep-on) echo "w.lock_screen { program={'sh', '/run/away-lock'} } w.bind('F2', w.displays_off, {locked=true})" >>/run/init.lua ;;
                sleep-idle) echo "w.lock_screen { program={'sh', '/run/away-lock'} } w.idle { lock=1, displays_off_locked=1 }" >>/run/init.lua ;;
                sleep-absent) echo "w.lock_screen { program={'/run/absent'} }" >>/run/init.lua ;;
                sleep-off) echo "w.lock_screen { before_sleep=false } w.idle { lock=500 }" >>/run/init.lua ;;
                sleep-none) echo "w.lock_screen { before_sleep=false } w.lid(false)" >>/run/init.lua ;;
                sleep-nolid) echo "w.lock_screen { program={'sh', '/run/away-lock'} } w.lid(false)" >>/run/init.lua ;;
            esac ;;
        media-marks) if [[ -e /tmp/media ]]; then echo "$(</tmp/media)"; fi ;;
        lock|lock-early)
            [[ -e /run/lock-in ]] || mkfifo /run/lock-in
            exec 10<>/run/lock-in
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" \
                ./test-shell lock probe "${action#lock-}" <&10 >/run/locker 2>&1 &
            locker=$! ;;
        lock-kill) kill -KILL "$locker"; wait "$locker" || true ;;
        pad-on)
            [[ -e /dev/uinput ]] || insmod uinput.ko.zst
            [[ -e /run/pad-in ]] || mkfifo /run/pad-in
            exec 11<>/run/pad-in
            : >/run/pad
            ./touchpad <&11 >/run/pad 2>&1 &
            pad=$!
            wait_log /run/pad ready
            udevadm settle --timeout=5 ;;
        lid-close) echo 1 >&17 ;;
        lid-open) echo 0 >&17 ;;
        lid-quick) printf '1\n0\n1\n0\n' >&17 ;;
        lid-blink) printf '0\n1\n' >&17 ;;
        # Ends the program and removes its device.
        pad-off) echo end >&11; wait "$pad" ;;
        pad-config)
            echo "local w = require('wadi')
                w.touchpad { natural_scroll = true, scroll_speed = 2, tap = false }
                w.swipe(3, 'up', {'sh', '-c', 'echo up >>/tmp/media'})
                w.swipe(3, 'down', {'sh', '-c', 'echo down >>/tmp/media'})
                w.swipe(3, 'left', w.focus_right, {repeating=true})
                w.swipe(3, 'right', w.focus_left, {repeating=true})" >/run/init.lua ;;
        pad-default) : >/run/init.lua ;;
        pad-*)
            # pad-move_3_0_-20_200
            action=${action#pad-}
            before=$(</run/pad)
            echo "${action//_/ }" >&11
            for ((attempt=0; attempt<200; attempt++)); do
                if [[ $(</run/pad) != "$before" ]]; then break; fi
                sleep .02
            done
            [[ $(</run/pad) != "$before" ]] ;;
        lock-end) echo >&10; wait "$locker" ;;
        lock-*) echo "${action#lock-}" >&10 ;;
        shot-*)
            # shot-1 or shot-1-cursor
            read -ra shot <<<"${action//-/ }"
            WLR_BACKENDS=headless WADI_TEST_SOCKET="$socket" ./test-capture "${shot[@]:1}" ;;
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
            done
            if [[ -e /run/locker ]]; then echo LOCKER; echo "$(</run/locker)"; fi ;;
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
            worker=
            for pid in $(<"/proc/$host/task/$host/children"); do
                if [[ $(<"/proc/$pid/comm") == wadi-nested ]]; then
                    [[ -z $worker ]]
                    worker=$pid
                fi
            done
            [[ $worker =~ ^[1-9][0-9]*$ && $(<"/proc/$worker/comm") == wadi-nested ]]
            case "$action" in
                hold-worker) kill -STOP "$worker" ;;
                release-worker) kill -CONT "$worker" ;;
                fail-worker) kill -KILL "$worker" ;;
            esac ;;
        connectors)
            for port in /sys/class/drm/card0-*; do
                echo "CONNECTOR ${port##*/} $(<"$port/status")"
            done ;;
        console) echo "CONSOLE $(</sys/class/tty/tty0/active) " ;;
        tty-scale) echo "local w = require('wadi')
            w.output('Virtual-1', { scale = 2 })
            w.bind('Super+F9', function() w.stop() end)" >/run/tty.lua ;;
        tty-gone) lost=0; if [[ -d login ]]; then login_over; else wait "$host"; fi ;;
        tty-time) trial 2 /payload/wadi-nested ;;
        tty-hung) trial 2 /payload/hung ;;
        session) session /payload; echo started ;;
        session-log) session_log ;;
        session-end) login_over; session_log ;;
        session-broken) session /missing; echo started ;;
        session-beside) : >/run/other; session /payload; echo started ;;
        session-private) session /payload --private; echo started ;;
        session-screen) session /payload --from-login-screen "</dev/null"; echo started ;;
        session-screen-broken) session /missing --from-login-screen "</dev/null"; echo started ;;
        session-said)
            log=$(</run/host)
            echo "${log##*LOGIN }" ;;
        session-over) login_over ;;
        tty-killed)
            # Dies while it owns the display and the keyboard. The profile
            # loss does the same with seatd.
            if [[ -d login ]]; then
                : >/run/host
                login "WADI_NESTED_PATIENCE=20 exec ./wadi-nested ${place[*]} --renderer=$renderer --wm-mode=$mode"
                wait_log /run/host "seat active"
                sleep .3
                kill -KILL "$host"
                login_over
            fi ;;
        kill-host)
            kill -KILL "$host"
            wait "$host" || lost=$? ;;
        kill-seat)
            kill -KILL "$manager"
            wait "$host" || lost=$?
            log=$(</run/host)
            echo "${log: -400}"
            # An ordinary failed exit, not a panic or a signal.
            [[ $lost == 1 && $log == *"the seat manager is gone"* ]] ;;
        restart-seat)
            # A killed manager leaves its console without a keyboard. The next
            # session takes that console over and restores it on exit.
            start_manager
            { sleep 1; printf q; } | seated >/run/again 2>&1
            [[ $(</run/again) == *"seat active"* ]] ;;
        quit) break ;;
        *) echo "LAB FAILED invalid seat command"; exit 1 ;;
    esac
    echo "LAB ACK"
done
if [[ -n $lost ]]; then
    for id in "${!apps[@]}"; do wait "${apps[$id]}" || true; done
else
    for id in "${!apps[@]}"; do
        echo close-parent >"/run/app$id"
        wait "${apps[$id]}"
    done
    printf q >&5
    wait "$host"
    [[ ! -e ${socket%/*} ]]
fi
if [[ -f seat && ! -d login ]]; then
    kill "$manager" 2>/dev/null || true
    wait "$manager" || true
fi
exec 5>&- 6>&- 7>&- 8>&-
echo "LAB INPUT EXIT"
