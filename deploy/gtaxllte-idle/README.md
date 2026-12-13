# SM-T585 screen-off power

This companion is for Sloppy OS on the revision 7 SM-T585 with the simple
framebuffer at 0x67000000 and the v7 audio kernel. It does not flash BOOT.
The module needs a matching configured build because it uses the kernel's
internal MMC host layout. Do not reuse it with another kernel configuration.

The service listens for backlight notifications. When brightness reaches zero
it requests a frame-boundary stop of DECON, pauses card detection on an empty
mmc2 and enables wlan0 power saving. It leaves the shared audio/display domain
and DSI command path powered. It restores scanout, rescans the slot and returns
Wi-Fi to low latency on wake. Insertions into an empty slot while dark are
detected on wake. A registered card continues to be polled.

The systemd suspend service powers down the QCA UART Bluetooth controller
before entering s2idle and restores it after resume, including on a failed
suspend attempt. An already powered-off controller stays off. An active
Bluetooth connection or failure to confirm power-down aborts suspend.
Use `systemctl suspend` so these hooks run. Writing /sys/power/state
directly bypasses them.

Automatic suspend is disabled by default. Set `Environment=SUSPEND_DELAY=120`
in a [Service] override for sloppy-idle to request suspend after two minutes
on battery with the screen dark, GPIO wake enabled and no open PCM devices.
The service asks systemd to check inhibitors. SSH and background tasks are
unavailable during suspend. Wi-Fi can take another 20–30 seconds to reconnect.

## Hardware results on 2026-12-13

On battery at zero brightness and 546 MHz, seven fuel-gauge samples taken
two seconds apart per step averaged 267 mA initially, 220 mA with Wi-Fi
power saving, 204 mA with empty-slot polling also paused, and 166 mA after
stopping scanout too. Restoring all controls returned the draw to 260 mA.
The empty slot's IRQ count stayed unchanged during both paused samples.
These short measurements include network activity and do not measure
suspended current or full battery runtime.

Before the Bluetooth change, the first s2idle cycle woke on the RTC
interrupt and reconnected to Wi-Fi.
The next cycle logged suspend entry and no exit before a forced restart.
There were Bluetooth timeouts after the first resume and SDIO messages
at the second suspend entry. With the controller off during sleep, six
consecutive RTC tests on the charger completed without HCI command timeouts.
The last three used the installed systemd hooks. All six wakes were RTC
interrupts, including a four-minute test. The exact point where the previous
kernel hung is unknown.

With the charger unplugged, the tablet suspended for 31 seconds. A short
physical Power press resumed it and lit the display. The kernel recorded
GPIO IRQ 54 in /sys/power/pm_wakeup_irq and the RTC alarm counter stayed
unchanged. Wi-Fi reconnected and Bluetooth returned to its powered state.

A second unplugged test used the two-minute automatic suspend policy.
The service requested suspend exactly 120 seconds after screen-off. The
tablet resumed on a test alarm after 36 seconds asleep. The kernel reported
eight successful suspend cycles and zero failures across both power sources.

## Build and install

From this directory on the build host, point TABLET_KERNEL to the native-linux
directory containing the matching source, compiler and v7-audio build. Use
KERNEL_OBJ to override the build directory. The temporary build uses its
.config and vmlinux.symvers without modifying the kernel build.

```sh
./build.sh
python3 -m unittest -v
ssh tablet 'mkdir -p -m700 ~/sloppy-idle-test'
scp gtaxllte-idle.ko idle.py install.sh sloppy-idle.service 90-sloppy-idle \
    sloppy-resume wake-test.py suspend_radio.py 50-sloppy-radio.conf tablet:sloppy-idle-test/
ssh -t tablet 'cd ~/sloppy-idle-test && sudo sh install.sh'
```

## Checks and rollback

Check `journalctl -u sloppy-idle`, `iw dev wlan0 get power_save` and
`/sys/module/gtaxllte_idle/parameters/{display_off,slot_paused}` on both
edges. Observe the mmc2 interrupt count in /proc/interrupts. Confirm a moving
display on wake. Check /sys/power/suspend_stats/success and the kernel log
for actual suspend entry and exit. Compare unplugged current_now readings
after the transitions settle.

For supervised testing only, `sudo python3 wake-test.py 5 awake` tests the
alarm while awake. Check the transient sloppy-wake timer in the journal.
`sudo python3 wake-test.py 30` schedules a backup alarm and asks systemd
to suspend. Have physical access for recovery in case resume fails.

To roll back on the tablet, run:

```sh
sudo systemctl disable --now sloppy-idle.service
sudo modprobe -r gtaxllte_idle
sudo rm -f /etc/systemd/system/systemd-suspend.service.d/50-sloppy-radio.conf
sudo systemctl daemon-reload
```

The inactive dispatcher and sleep hook do nothing with the module unloaded.
