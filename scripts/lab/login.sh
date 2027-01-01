# Sourced by input.sh. Starts Wadi in a real login session, with the same
# system programs as an ordinary Arch computer instead of seatd.
SL=/payload/login
lib() { LD_LIBRARY_PATH=$SL/lib "$@"; }
sc() { lib $SL/systemctl --no-pager "$@"; }
# There is no cp. Bash can copy text, and a bind mount replaces the rest.
put() { printf '%s\n' "$(<"$1")" >"$2"; }
start_login() {
    local units=/etc/systemd/system unit
    lib $SL/mkdir -p /etc/dbus-1 /etc/pam.d /run/dbus /var/lib /run/user $units \
        /usr/share/polkit-1/actions /usr/share/polkit-1/rules.d /etc/polkit-1/rules.d
    echo "polkitd:x:102:102:polkitd:/:/bin/bash" >>/etc/passwd
    echo "polkitd:x:102:" >>/etc/group
    # The service manager itself loads PAM and has no library path.
    for unit in libpam.so.0 libaudit.so.1; do
        : >/usr/lib/$unit
        mount --bind $SL/lib/$unit /usr/lib/$unit
    done
    put $SL/org.freedesktop.login1.policy /usr/share/polkit-1/actions/org.freedesktop.login1.policy
    for unit in auth account; do echo "$unit required $SL/pam_permit.so"; done >/etc/pam.d/wadi-lab
    echo "session required $SL/pam_systemd.so class=user-light type=tty" >>/etc/pam.d/wadi-lab
    echo '<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>system</type><listen>unix:path=/run/dbus/system_bus_socket</listen><auth>EXTERNAL</auth>
<policy context="default"><allow user="*"/><allow own="*"/><allow send_type="method_call"/>
<allow send_type="signal"/><allow send_requested_reply="true" send_type="method_return"/>
<allow send_requested_reply="true" send_type="error"/><allow receive_type="method_call"/>
<allow receive_type="method_return"/><allow receive_type="error"/><allow receive_type="signal"/>
</policy></busconfig>' >/etc/dbus-1/lab.conf
    unit() { printf '%s\n' '[Unit]' DefaultDependencies=no '[Service]' "Environment=LD_LIBRARY_PATH=$SL/lib" "${@:2}" >"$units/$1"; }
    printf '%s\n' '[Unit]' DefaultDependencies=no '[Socket]' ListenStream=/run/dbus/system_bus_socket >$units/dbus.socket
    unit dbus.service "ExecStart=$SL/dbus-daemon --config-file=/etc/dbus-1/lab.conf --nofork --nopidfile --address=systemd:"
    unit systemd-logind.service Type=notify BusName=org.freedesktop.login1 FileDescriptorStoreMax=768 "ExecStart=$SL/systemd-logind" \
        "RuntimeDirectory=systemd/sessions systemd/seats systemd/users systemd/inhibit systemd/shutdown"
    unit polkit.service Type=notify-reload BusName=org.freedesktop.PolicyKit1 "ExecStart=$SL/polkitd --no-debug"
    unit user-runtime-dir@.service Type=oneshot RemainAfterExit=yes User=%i \
        RuntimeDirectory=user/%i RuntimeDirectoryMode=0700 "ExecStart=/bin/bash -c :"
    printf '%s\n' '[Unit]' DefaultDependencies=no '[Service]' User=wadi PAMName=wadi-lab \
        TTYPath=/dev/tty1 StandardInput=tty StandardOutput=append:/run/host StandardError=inherit \
        WorkingDirectory=/payload "Environment=HOME=/tmp XDG_CONFIG_HOME=$XDG_CONFIG_HOME" \
        "ExecStart=/bin/bash /run/login-run" >$units/wadi-login.service
    # Without these tags the displays and input devices belong to no seat.
    lib $SL/mkdir -p /run/udev/rules.d
    put $SL/71-seat.rules /run/udev/rules.d/71-seat.rules
    udevadm control --reload
    udevadm trigger --action=add --subsystem-match=drm --subsystem-match=input --subsystem-match=graphics
    udevadm settle --timeout=5
    sc daemon-reload
    for unit in dbus.socket dbus.service polkit.service systemd-logind.service; do
        sc start $unit || { sc status -n 0 $unit; return 1; }
    done
}
# Start a new login on the first console that runs one command, and wait until it
# speaks. Until then the log still ends with what the last one said, and a key
# would be lost, because the service empties the console before it starts.
login() {
    local before= log i
    if [[ -e /run/host ]]; then before=$(</run/host); fi
    printf '%s\n' 'echo "LOGIN $XDG_SESSION_ID $XDG_SESSION_TYPE $XDG_SEAT $XDG_VTNR"' "$1" >/run/login-run
    sc start wadi-login.service
    host=$(sc show -P MainPID wadi-login.service)
    for ((i=0; i<500; ++i)); do
        if [[ -e /run/host ]]; then
            log=$(</run/host)
            if [[ ${log:${#before}} == *"LOGIN "* ]]; then return; fi
        fi
        sleep .02
    done
    echo "LAB FAILED the login did not start"
    return 1
}
# The installed command, with a shipped setup, the given compositor folder and
# more words for the command line.
session() {
    lib $SL/mkdir -p /run/session/wadi
    echo "require('wadi').setup('floating')" >/run/session/wadi/init.lua
    # An old log would look like a session that already runs.
    if [[ -e /tmp/state/wadi/session.log ]]; then : >/tmp/state/wadi/session.log; fi
    login "XDG_CONFIG_HOME=/run/session XDG_STATE_HOME=/tmp/state XDG_DATA_DIRS=/payload/share WADI_LIB=$1 PATH=/payload/login/bin:/usr/bin bash ./wadi-session ${*:2} --renderer=$renderer --wm-mode=$mode; echo OPEN SHELL"
}
session_log() { if [[ -e /tmp/state/wadi/session.log ]]; then echo "$(</tmp/state/wadi/session.log)"; fi; }
login_over() {
    for ((i=0; i<200; ++i)); do
        [[ $(sc is-active wadi-login.service || true) != active ]] && return
        sleep .1
    done
    return 1
}
