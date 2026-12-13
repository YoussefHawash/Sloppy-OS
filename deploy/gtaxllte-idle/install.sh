#!/bin/sh
# Run as root on the tablet after copying the module and its service together.
set -eu
cd "$(dirname "$0")"
test "$(id -u)" = 0
test -e /sys/class/backlight/panel/actual_brightness
test -x /usr/sbin/iw
test -x /usr/bin/fuser
test -x /usr/bin/python3
test "$(modinfo -F vermagic ./gtaxllte-idle.ko | cut -d' ' -f1)" = "$(uname -r)"
systemctl stop sloppy-idle.service 2>/dev/null || :
if [ -d /sys/module/gtaxllte_idle ]; then modprobe -r gtaxllte_idle; fi
install -Dm644 gtaxllte-idle.ko "/lib/modules/$(uname -r)/updates/gtaxllte-idle.ko"
depmod -a
install -Dm755 idle.py /usr/local/libexec/sloppy-idle.py
install -Dm644 sloppy-idle.service /etc/systemd/system/sloppy-idle.service
install -Dm755 90-sloppy-idle /etc/NetworkManager/dispatcher.d/90-sloppy-idle
install -Dm755 sloppy-resume /usr/lib/systemd/system-sleep/sloppy-resume
systemctl daemon-reload
systemctl enable --now sloppy-idle.service
systemctl is-active sloppy-idle.service
