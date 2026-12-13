#!/usr/bin/python3
"""Quiesce the SM-T585 QCA UART radio across systemd suspend."""
from pathlib import Path
import subprocess
import sys

RESTORE = Path("/run/sloppy-restore-bluetooth")
RADIO = Path("/sys/bus/serial/devices/serial0-0/driver")


def management(*args):
    # btmgmt needs a pollable stdin when launched by systemd.
    return subprocess.run(
        ["/usr/bin/btmgmt", "-i", "hci0", *args], input="", text=True,
        stdout=subprocess.PIPE, timeout=15, check=True,
    ).stdout


def powered():
    for line in management("info").splitlines():
        if line.strip().startswith("current settings:"):
            return "powered" in line.split()
    raise RuntimeError("Cannot determine controller power state")


def prepare():
    if RADIO.resolve().name != "hci_uart_qca" or not powered():
        return
    if management("con").strip():
        raise RuntimeError("Bluetooth connection active, deferring suspend")
    # ExecStopPost also runs if preparation or suspend fails.
    RESTORE.touch(mode=0o600)
    management("power", "off")
    if powered():
        raise RuntimeError("Bluetooth did not power down")
    print("Bluetooth powered down for suspend")


def restore():
    if RESTORE.exists():
        if not powered():
            management("power", "on")
        if not powered():
            raise RuntimeError("Bluetooth did not recover")
        RESTORE.unlink()
        print("Bluetooth restored")


if __name__ == "__main__":
    {"pre": prepare, "post": restore}[sys.argv[1]]()
