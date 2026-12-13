#!/usr/bin/python3
"""Arm a one-shot RTC alarm and exercise the installed suspend hooks."""
import os
import subprocess
import sys

seconds = int(sys.argv[1])
if seconds < 5:
    raise SystemExit("Allow at least five seconds for the alarm")
subprocess.run([
    "systemd-run", "--collect", f"--unit=sloppy-wake-{os.getpid()}",
    f"--on-active={seconds}s", "--timer-property=WakeSystem=yes",
    "--timer-property=AccuracySec=1s", "/usr/bin/true",
], check=True)
if "awake" not in sys.argv:
    subprocess.run(["systemctl", "--check-inhibitors=yes", "suspend"], check=True)
