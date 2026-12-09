# TASK-027 disposable Fedora 45 verification image. Rootless podman only; run with
# --systemd=always and the systemd entrypoint so the user manager can start (see task-027-clean.py).
FROM registry.fedoraproject.org/fedora:45
RUN dnf -y --setopt=install_weak_deps=False install \
        systemd systemd-pam dbus-daemon dbus-broker xorg-x11-server-Xvfb xorg-x11-xauth procps-ng sqlite \
        util-linux shadow-utils coreutils findutils tar gzip \
        /usr/bin/WebKitWebDriver \
    && dnf clean all
