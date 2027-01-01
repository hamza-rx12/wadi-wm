# Fedora 45 supplies Sway, grim and Foot with colors-dark. Sway is the private
# parent of Wadi, and Mesa renders in software.
# Keep the base digest fixed and report the installed package versions.
FROM registry.fedoraproject.org/fedora@sha256:fb43adac0dba253d719715aa2fe34f7067c2cc90e6d259066f48a50849f28d6f AS nested
# Fedora gives sway a file capability, which a container without capabilities
# refuses to run.
RUN dnf -y --repo=fedora --repo=updates --setopt=install_weak_deps=False install \
        python3 foot dejavu-sans-mono-fonts grim xkeyboard-config \
        sway wayland-utils wl-clipboard mesa-dri-drivers mesa-libEGL mesa-libGLES libwayland-egl \
        xwayland-satellite xterm xclip xprop xwininfo wmctrl \
        gtk3 gobject-introspection python3-gobject python3-cairo cairo-gobject \
    && setcap -r /usr/bin/sway \
    && rpm -q foot grim sway mesa-dri-drivers xwayland-satellite xorg-x11-server-Xwayland gtk3 \
    && dnf clean all
WORKDIR /wadi
USER 65534:65534

# Large, and only for the check of its windows and its picker.
FROM nested AS chromium
USER 0:0
RUN dnf -y --repo=fedora --repo=updates --setopt=install_weak_deps=False install chromium \
    && rpm -q chromium \
    && dnf clean all
USER 65534:65534
