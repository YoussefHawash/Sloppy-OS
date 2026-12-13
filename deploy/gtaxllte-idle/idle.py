#!/usr/bin/python3
"""Screen-off power policy for Sloppy OS on the SM-T585."""
import os
from pathlib import Path
import select
import signal
import subprocess
import time

PANEL = Path("/sys/class/backlight/panel/actual_brightness")
PARAM = Path("/sys/module/gtaxllte_idle/parameters")
ONLINE = Path("/sys/class/power_supply/sm5703-charger/online")
WAKE = Path("/sys/bus/platform/devices/gpio-keys/power/wakeup")
DELAY = int(os.environ.get("SUSPEND_DELAY", "120"))


def run(*args):
    try:
        return subprocess.run(args, timeout=10, check=False).returncode
    except (OSError, subprocess.TimeoutExpired) as error:
        print(error)
        return -1


def control(name, off):
    try:
        (PARAM / name).write_text("1" if off else "0")
    except OSError as error:
        print(name, error)
        return False
    return True


def wifi(off):
    return run("/usr/sbin/iw", "dev", "wlan0", "set", "power_save",
               "on" if off else "off") == 0


def apply(off):
    if not control("display_off", off) and not off:
        # A failed restart must not leave a lit but frozen panel indefinitely.
        raise RuntimeError("display scanout did not restart")
    control("slot_paused", off)
    if not wifi(off):
        print("could not set Wi-Fi power saving")
    print("screen off" if off else "screen on")


def can_suspend():
    # This kernel omits ALSA procfs. An open PCM is a conservative busy signal.
    pcm = list(Path("/dev/snd").glob("pcm*"))
    return (ONLINE.read_text().strip() == "0"
            and WAKE.read_text().strip() == "enabled"
            and (not pcm or run("/usr/bin/fuser", "-s", *pcm) == 1)
            and PANEL.read_text().strip() == "0")


def monitor():
    # The backlight core notifies actual_brightness after each sysfs write.
    with PANEL.open() as panel:
        poll = select.poll()
        poll.register(panel, select.POLLPRI | select.POLLERR)
        previous = None
        while True:
            panel.seek(0)
            off = int(panel.read()) == 0
            if off != previous:
                apply(off)
                previous = off
                deadline = time.monotonic() + DELAY
            if not off or DELAY <= 0:
                poll.poll()
                continue
            remaining = deadline - time.monotonic()
            if remaining > 0:
                poll.poll(max(1, int(remaining * 1000)))
                continue
            if can_suspend():
                print("requesting suspend")
                run("/usr/bin/systemctl", "--check-inhibitors=yes", "suspend")
            deadline = time.monotonic() + max(30, DELAY)


def stop(*_):
    raise SystemExit


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, stop)
    try:
        monitor()
    finally:
        control("display_off", False)
        control("slot_paused", False)
        wifi(False)
