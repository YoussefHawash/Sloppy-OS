#!/usr/bin/python3
"""One-shot suspend test with a CLOCK_BOOTTIME_ALARM recovery timer."""
import os
from pathlib import Path
import sys
import time

seconds = int(sys.argv[1])
alarm = os.timerfd_create(9)  # CLOCK_BOOTTIME_ALARM
os.timerfd_settime(alarm, initial=seconds)
print("armed", seconds, flush=True)
start = time.clock_gettime(time.CLOCK_BOOTTIME)
if "awake" in sys.argv:
    os.read(alarm, 8)
else:
    Path("/sys/power/state").write_text("freeze")
print("elapsed", time.clock_gettime(time.CLOCK_BOOTTIME) - start, flush=True)
