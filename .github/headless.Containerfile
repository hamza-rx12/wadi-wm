# Fedora 45 supplies modern River, wlr-randr and Foot with colors-dark.
# Keep the base digest fixed and report the installed package versions.
# Build one target: river, or nested for Wadi's own compositor.
FROM registry.fedoraproject.org/fedora@sha256:fb43adac0dba253d719715aa2fe34f7067c2cc90e6d259066f48a50849f28d6f AS base
RUN dnf -y --repo=fedora --repo=updates --setopt=install_weak_deps=False install \
        python3 foot dejavu-sans-mono-fonts wtype grim wlr-randr xkeyboard-config \
    && rpm -q foot wtype grim wlr-randr \
    && dnf clean all
WORKDIR /wadi

FROM base AS river
RUN dnf -y --repo=fedora --repo=updates --setopt=install_weak_deps=False install river \
    && rpm -q river \
    && dnf clean all
USER 65534:65534
CMD ["python3", "-B", "scripts/headless.py", "--outputs", "--keyboard", "--pointer", "--shell", "--xdg"]

# Sway is the private parent and Mesa renders in software. Fedora gives sway
# a file capability, which a container without capabilities refuses to run.
FROM base AS nested
RUN dnf -y --repo=fedora --repo=updates --setopt=install_weak_deps=False install \
        sway wayland-utils wl-clipboard mesa-dri-drivers mesa-libEGL mesa-libGLES libwayland-egl \
        xwayland-satellite xterm xclip xprop xwininfo wmctrl \
        gtk3 gobject-introspection python3-gobject python3-cairo cairo-gobject \
    && setcap -r /usr/bin/sway \
    && rpm -q sway mesa-dri-drivers xwayland-satellite xorg-x11-server-Xwayland gtk3 \
    && dnf clean all
USER 65534:65534

# Large, and only for the check of its windows and its picker.
FROM nested AS chromium
USER 0:0
RUN dnf -y --repo=fedora --repo=updates --setopt=install_weak_deps=False install chromium \
    && rpm -q chromium \
    && dnf clean all
USER 65534:65534
