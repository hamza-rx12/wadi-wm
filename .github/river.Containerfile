# Fedora 45 supplies modern River, wlr-randr and Foot with colors-dark.
# Keep the base digest fixed and report the installed package versions.
FROM registry.fedoraproject.org/fedora@sha256:fb43adac0dba253d719715aa2fe34f7067c2cc90e6d259066f48a50849f28d6f
RUN dnf -y --repo=fedora --repo=updates --setopt=install_weak_deps=False install \
        river python3 foot dejavu-sans-mono-fonts wtype grim wlr-randr xkeyboard-config \
    && rpm -q river foot wtype grim wlr-randr \
    && dnf clean all
USER 65534:65534
WORKDIR /wadi
CMD ["python3", "-B", "scripts/headless.py", "--outputs", "--keyboard", "--pointer", "--shell", "--xdg"]
