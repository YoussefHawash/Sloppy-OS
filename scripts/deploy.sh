#!/bin/sh
# Build and install the assistant on the tablet over SSH, then (re)start it.
#   scripts/deploy.sh                 build + install + restart
#   DECK_HOST=user@ip scripts/deploy.sh
# If ./deck-config.json exists (from `assistant spotify-auth`), it is installed as
# the Spotify login; ./smarthome-config.json (from scripts/tuya-keys.py) as the
# Smart Home switch keys.
set -eu
cd "$(dirname "$0")/.."
HOST=${DECK_HOST:-tablet}

./scripts/build-tablet.sh
# CPU speed module (needs the tablet kernel tree; skipped when it isn't here).
if [ -d "${TABLET_KERNEL:-$HOME/Downloads/tablet-kernel/native-linux}" ]; then
    ./deploy/exynos7870-cpufreq/build.sh >/dev/null
fi
scp -q target/aarch64-unknown-linux-gnu/release/assistant deploy/assistant.service \
    deploy/90-assistant-backlight.rules deploy/assistant.sudoers deploy/assistant-wifi \
    deploy/serial-getty-ttyGS0-no-tty-reset.conf deploy/journald-size.conf deploy/exynos7870-cpufreq/e7870-cpufreq.conf "$HOST":/tmp/
if [ -f deploy/exynos7870-cpufreq/e7870-cpufreq.ko ]; then
    scp -q deploy/exynos7870-cpufreq/e7870-cpufreq.ko "$HOST":/tmp/
fi

if [ -f deck-config.json ]; then
    ssh "$HOST" 'mkdir -p ~/.config/assistant && chmod 700 ~/.config/assistant'
    scp -q deck-config.json "$HOST":.config/assistant/spotify.json
    ssh "$HOST" 'chmod 600 ~/.config/assistant/spotify.json'
fi

# Smart Home switch keys (from scripts/tuya-keys.py).
if [ -f smarthome-config.json ]; then
    ssh "$HOST" 'mkdir -p ~/.config/assistant && chmod 700 ~/.config/assistant'
    scp -q smarthome-config.json "$HOST":.config/assistant/smarthome.json
    ssh "$HOST" 'chmod 600 ~/.config/assistant/smarthome.json'
fi

# -t so sudo can ask for the password on your terminal.
ssh -t "$HOST" 'sudo sh -c "
    set -e
    visudo -cqf /tmp/assistant.sudoers
    install -m 0755 /tmp/assistant /usr/local/bin/assistant
    install -m 0644 /tmp/assistant.service /etc/systemd/system/assistant.service
    install -m 0644 /tmp/90-assistant-backlight.rules /etc/udev/rules.d/90-assistant-backlight.rules
    install -D -m 0755 /tmp/assistant-wifi /usr/local/libexec/assistant-wifi
    install -m 0440 /tmp/assistant.sudoers /etc/sudoers.d/assistant
    install -D -m 0644 /tmp/serial-getty-ttyGS0-no-tty-reset.conf /etc/systemd/system/serial-getty@ttyGS0.service.d/no-tty-reset.conf
    install -D -m 0644 /tmp/journald-size.conf /etc/systemd/journald.conf.d/size.conf
    # Old console helpers (the app replaces them) and background package jobs.
    systemctl disable --now gtaxllte-autorotate.service gtaxllte-powerkey.service gtaxllte-touchscroll.service gtaxllte-console-keyboard.service gtaxllte-status.service apt-daily.timer apt-daily-upgrade.timer man-db.timer || true
    # CPU speed module: loaded at boot (it starts at the boot speed; the app raises it).
    if [ -f /tmp/e7870-cpufreq.ko ]; then
        install -D -m 0644 /tmp/e7870-cpufreq.ko /lib/modules/\$(uname -r)/updates/e7870-cpufreq.ko
        install -m 0644 /tmp/e7870-cpufreq.conf /etc/modules-load.d/e7870-cpufreq.conf
        depmod -a
        lsmod | grep -q ^e7870_cpufreq || modprobe e7870-cpufreq || true
        rm -f /tmp/e7870-cpufreq.ko
    fi
    rm -f /tmp/e7870-cpufreq.conf
    rm -f /tmp/assistant /tmp/assistant.service /tmp/90-assistant-backlight.rules /tmp/assistant.sudoers /tmp/assistant-wifi /tmp/serial-getty-ttyGS0-no-tty-reset.conf /tmp/journald-size.conf
    udevadm trigger --subsystem-match=backlight --action=add
    systemctl daemon-reload
    systemctl enable assistant.service
    systemctl try-restart sloppy-home.service || true # the web app's Smart Home helper, same program
    # Never hang here: if systemd waits on the /dev/console lock (held by the
    # USB-serial login), restart that login so the lock is released.
    if ! timeout 25 systemctl restart assistant.service; then
        echo \"restart stuck: releasing the console lock\"
        pkill -x agetty || true
        sleep 3
        systemctl is-active assistant.service
    fi
"'
echo "deployed; logs: ssh $HOST journalctl -u assistant -f"
