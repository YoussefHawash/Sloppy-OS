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

After two minutes on battery with the screen dark, enabled GPIO wake and no
open PCM devices, the service asks systemd to suspend with inhibitor checks.
The current kernel offers suspend-to-idle. SSH, network controls and background
tasks are unavailable during suspend. Power and Home are the configured wake
keys. Charging keeps the tablet available on the network. Set
`Environment=SUSPEND_DELAY=0` under `[Service]` in a systemd override to keep
network access on battery too. Positive values set the delay in seconds.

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
    sloppy-resume wake-test.py tablet:sloppy-idle-test/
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
alarm while awake. `sudo python3 wake-test.py 20` requests one kernel freeze
with a wake alarm. Have physical access for recovery in case resume fails.
The direct kernel test bypasses systemd sleep hooks and inhibitors.

To roll back on the tablet, run:

```sh
sudo systemctl disable --now sloppy-idle.service
sudo modprobe -r gtaxllte_idle
```

The inactive dispatcher and sleep hook do nothing with the module unloaded.
