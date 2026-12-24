# Kernel and system changes (SM-T585 Debian tablet)

Everything changed on the tablet's kernel and operating system during the
assistant/Spotify-deck work (2026-11-28 → 2026-11-29). The goal of each change and
how to undo it are listed.

See the [kernel build instructions](../kernel/README.md) for the source in this
repository. The local build described below lives at
`~/Downloads/tablet-kernel/native-linux`.

---

## 1. What is running now

| | |
|---|---|
| Flashed BOOT image | `native-linux/install/SM-T585-rev7-debian-boot-v6-cpupm.img` |
| SHA-256 | `1203612055ab50b20f5f5d3cf589e4ca5aeb0930634594f8f14b79b346887f36` |
| Kernel | Linux 6.18.65 `#2 SMP Sat Nov 28 21:26:23 EET 2026` |
| Built from | `native-linux/hardware/v4-cpupm/` |

The v6 image is **boot-v4 with only these differences**:

1. Kernel: four power options + one new driver (section 2).
2. Device tree: Wi-Fi bus clock 25 → 50 MHz, and a CPU idle state (section 3).
3. The initramfs and boot command line (`rdinit=/init loglevel=7`) are **byte-for-byte
   the ones from boot-v4**. All your modules and init logic are unchanged.

### Image history

| Image | What | Status |
|---|---|---|
| `boot-v4.img` | Your image before this work | Deleted 2026-11-29 (Downloads cleanup) |
| `install/sdio50/…boot-v5-sdio50.img` | v4 + Wi-Fi 50 MHz only | Built, never flashed |
| `…boot-v5-idle-sdio50.img` | + tickless idle + PSCI cpuidle | Flashed 2026-11-28; the CPU sleep state hung cores (no PMU driver yet) |
| `…boot-v6-cpupm.img` | + Exynos7870 PMU CPU power-down driver | **Flashed, in use** |

---

## 2. Kernel configuration (`hardware/v4-cpupm/options.config`)

Starting point: your `hardware/v2/options.config`. Added:

| Option | Why |
|---|---|
| `CONFIG_NO_HZ_IDLE=y` | Tickless idle. Before, every core woke **250×/s** even when idle (`HZ_PERIODIC`). |
| `CONFIG_CPU_IDLE=y` | CPU idle framework (there was none: cores could only `WFI`). |
| `CONFIG_CPU_IDLE_GOV_MENU=y` | Idle governor that picks the sleep depth. |
| `CONFIG_ARM_PSCI_CPUIDLE=y` | Enters idle states through the firmware's PSCI `CPU_SUSPEND`. |
| `CONFIG_DT_IDLE_STATES=y` | Idle states described in the device tree. |
| `CONFIG_EXYNOS7870_CPUPM=y` | New local driver, see 2.2. |

`MODVERSIONS` is off and the release string is still `6.18.65`, so all existing
modules (gtaxllte-drivers deb, initramfs modules) load unchanged.

The full config diff against v2 (`obj/.config`) is exactly those lines plus what they
select automatically: `CPU_IDLE_MULTIPLE_DRIVERS`, `NO_HZ_COMMON`, `TICK_ONESHOT`, and
`HZ_PERIODIC` removed.

### 2.1 Patch: idle states can start disabled — `dt-idle-default-off.patch`

File: `linux-6.18.65/drivers/cpuidle/dt_idle_states.c` (the change is
`hardware/v4-cpupm/dt-idle-default-off.patch`).

A device-tree idle state with the property `linux,default-off` is registered with
`CPUIDLE_FLAG_OFF`, i.e. **disabled until userspace enables it** in
`/sys/devices/system/cpu/cpuN/cpuidle/state1/disable`.

Why: a broken idle state hangs cores. With this, the kernel always boots safely and a
reboot is a guaranteed way back. Only device trees that contain the property are
affected.

### 2.2 New driver: `drivers/soc/samsung/exynos7870-cpupm.c` — `exynos7870-cpupm.patch`

**The problem it fixes.** Samsung's firmware only powers a core down in PSCI
`CPU_SUSPEND` if the chip's power management unit (PMU) was told first. Without that,
the core stays stuck inside the firmware forever. This is what happened to CPU 7 on the
v5 image.

**What Samsung's kernel does** (stock source `kernel/drivers/soc/samsung/exynos-pmu.c`,
`exynos_cpu_down()` / `exynos_cpu_up()`), and what this driver copies:

- PMU base: `0x10480000` (`samsung,exynos7870-pmu` node).
- Per-core register `CPU_CONFIGURATION` at `0x2000 + ((cluster << 2) | core) × 0x80`.
- Low 4 bits = "local power config": `0xF` = stay on, `0` = power off at the next `WFI`.

Driver behaviour (a CPU-PM notifier, about 90 lines):

| Event | Action on the current core's register |
|---|---|
| `CPU_PM_ENTER` (core about to enter the power-down state) | local power bits → `0` |
| `CPU_PM_EXIT` / `CPU_PM_ENTER_FAILED` | local power bits → `0xF` |

At boot it logs all 8 cores' registers:
`exynos7870-cpupm: cluster 0 core 0 config 0x8000000f status 0x6000f` … (all on).

Other source edits: `drivers/soc/samsung/Kconfig` (new option) and `Makefile` (one
line). The full change is `hardware/v4-cpupm/exynos7870-cpupm.patch`.

> **Note:** the patches are applied in the shared tree `linux-6.18.65`. They change nothing
> unless `CONFIG_EXYNOS7870_CPUPM=y` / `linux,default-off` are used, so your other
> candidates (v2 …) still build identically.

---

## 3. Device tree changes (`hardware/v4-cpupm/v4-cpupm.dts`)

Source: the DTB **extracted from the flashed boot-v4 image** (not rebuilt from your
DTS), decompiled, then edited. That guarantees nothing else changed. Diff vs boot-v4:

### 3.1 Wi-Fi SDIO bus: 25 → 50 MHz

```
mmc@13550000 { max-frequency = <50000000>;   /* was 25000000 */ }
```

The controller already declared `cap-sd-highspeed`; your hardware DTS capped it at
25 MHz (`hardware/exynos7870-gtaxllte-hardware.dts`). Samsung's stock kernel runs this
bus at up to 208 MHz (SDR104), so 50 MHz is conservative.

### 3.2 CPU idle state

```
cpus {
    idle-states {
        entry-method = "psci";
        CPU_SLEEP: cpu-sleep {
            compatible = "arm,idle-state";
            idle-state-name = "c2";
            arm,psci-suspend-param = <0x10000>;   /* core power-down, from stock DT */
            entry-latency-us = <35>;               /* stock values */
            exit-latency-us = <90>;
            min-residency-us = <750>;
            local-timer-stop;     /* the core's arch timer stops when powered off */
            linux,default-off;    /* boots disabled, see 2.1 */
        };
    };
    cpu@0 … cpu@103 { cpu-idle-states = <&CPU_SLEEP>; }   /* all 8 cores */
};
```

`local-timer-stop` is needed because this device tree uses the per-core ARM timer, which
stops in power-down (stock Android uses the always-on MCT instead). The kernel then uses
its software "hrtimer broadcast": one awake core wakes the others.

### 3.3 Rebuilding

```sh
cd ~/Downloads/tablet-kernel/native-linux
sh hardware/v4-cpupm/build.sh           # kernel → hardware/v4-cpupm/obj/arch/arm64/boot/Image
sh hardware/v4-cpupm/make-image.sh      # DTB + package + verify → install/…boot-v6-cpupm.img
```

`make-image.sh` uses your `package_recovery.py` / `verify_recovery.py`. Running it again
(checked 2026-11-29) with the same tool reproduces it **byte-identically**, so the
packaging itself changes nothing. It needs `tablet-kernel/stock/boot.img` and
`stock/stock-components/dt` as the header template (both from the stock AP firmware).

---

## 4. System configuration on the tablet (Debian)

| What | Where | Why |
|---|---|---|
| Deep sleep enabled at boot on **CPUs 1–7** | `/etc/systemd/system/cpu-deep-idle.service` (enabled) | Turns the `c2` state on after boot (it starts disabled). **CPU 0 is deliberately left out**, see 5.2. |
| Assistant app service | `/etc/systemd/system/assistant.service` (enabled) | The app; see `docs/assistant-app.md`. |
| Backlight writable by group `video` | `/etc/udev/rules.d/90-assistant-backlight.rules` | The app turns the screen off/on and sets brightness. |
| Power off / reboot without password | `/etc/sudoers.d/assistant` | Only `systemctl poweroff` and `systemctl reboot`, for the app's power menu. |
| SM-T585 restart flag | `/lib/modules/6.18.65/updates/gtaxllte-restart.ko`, loaded by `/etc/modules-load.d/gtaxllte-restart.conf` | Sets Samsung's INFORM2 restart flag just before a kernel reboot so the tablet powers back on. Source is in `deploy/exynos7870-restart/`. Rebuild against the tablet kernel when changing kernel versions. |
| CPU speed module `e7870-cpufreq` | `/lib/modules/6.18.65/updates/e7870-cpufreq.ko`, loaded by `/etc/modules-load.d/e7870-cpufreq.conf`; the app sets `/sys/module/e7870_cpufreq/parameters/khz` (group `theta`, by `assistant.service`) | The kernel has no cpufreq, so the CPU stayed at the bootloader's 902 MHz. See 4.1. Source in `deploy/exynos7870-cpufreq/`; rebuild against the tablet kernel when changing kernel versions. |
| User `theta` added to groups `video`, `input` | `usermod` | Framebuffer and touchscreen access. |
| Timezone `Africa/Cairo` | `timedatectl` | Was UTC; matches your PC. |
| Wi-Fi profile `deck-wifi` (WPA-PSK, autoconnect, **power-save off**) | NetworkManager | `nmcli device wifi connect` failed (`key-mgmt` missing); power-save caused 100–190 ms ping spikes. |
| `libfontconfig1` + deps (6 packages) | dpkg, from Debian 13 arm64 | Needed by the app's text engine. Downloaded on the PC, MD5-checked against the tablet's apt index. |
| SSH key login from the PC | `~/.ssh/authorized_keys`; PC: `~/.ssh/tablet_deck`, `Host tablet` in `~/.ssh/config` | Deploying over Wi-Fi. |
| Console services stopped while the app runs | done by `assistant.service` `ExecStartPre` | `gtaxllte-console-keyboard`, `-keyboard-guard`, `-touchscroll`, `-autorotate`, `-powerkey`, `getty@tty1` drew over the app or brought the keyboard back. All but `getty@tty1` have been **disabled** at boot since 2026-12-25 (`-keyboard-guard` only starts with the keyboard), as have `gtaxllte-status` and the `apt-daily`, `apt-daily-upgrade` and `man-db` timers. |
| Log size cap | `/etc/systemd/journald.conf.d/size.conf` | Keeps the journal at 32 MB. |
| Removed | `spotify-deck.service`, `/usr/local/bin/spotify-deck` | Replaced by `assistant`. |

### 4.1 CPU speed: `e7870-cpufreq` (2026-11-29)

The bootloader starts both CPU clusters at **902.2 MHz** with BUCK1 (the CPU rail, shared
by both clusters) at **700 mV**, and this kernel (`CONFIG_CPU_FREQ` off, no 7870 CPU clock
driver) never changes that. The module moves both clusters between Samsung's own levels.
It loads at boot at 902.2 MHz and changes nothing until something writes `khz`:

```sh
echo 1586000 > /sys/module/e7870_cpufreq/parameters/khz   # highest level not above it
cat /sys/module/e7870_cpufreq/parameters/khz               # current level
```

The app asks for **1586 MHz while the screen is on and 546 MHz while it is off**.

| Level | PLL p/m/s | BUCK1 (Samsung + 12.5 mV margin) | SRAM EMA |
|---|---|---|---|
| 546 MHz | 3/126/1 | 618.75 mV | 0x12492 |
| 756.6 MHz | 5/291/1 | 681.25 mV | 0x12492 |
| 902.2 MHz (boot) | 5/347/1 | 718.75 mV (bootloader: 700) | 0x12492 |
| 1144 / 1352 / 1482 MHz | 3/132, 3/156, 3/171, s=0 | 806.25 / 881.25 / 937.5 mV | 0x12492 |
| 1586 MHz | 3/183/0 | 987.5 mV | 0x1B6D2 |

**Where the numbers come from** (nothing guessed):
- PLL P/M/S and the HPM divider per level: the ECT table inside the stock bootloader
  (`stock/BL_…tar.md5` → `sboot.bin`, "PARA1001" at 0x2cc00; PLL and DVFS blocks). The
  other cluster dividers are the same at every level.
- Voltage: the ECT ASV block, table **5**, group **9**, which is what this chip's eFuses
  say (0x100D9000, read through the EL3 monitor with Samsung's SMC -101: words
  `0x00090009 … 0x00091e85`, no SSA offsets, no EMA fuse). Cross-check: that table gives
  706 mV at 902 MHz and the bootloader set 700.
- Sequence: Samsung's pwrcal `transition()` + `exynos-mp-cpufreq`: going up, EMA for the
  new voltage, raise BUCK1 (PMIC S2MPU05 register B1CTRL2, 6.25 mV steps), then each
  cluster's PLL is retuned while the cluster runs from its 800 MHz switch clock (on a
  core of that cluster); going down, the reverse.

The module refuses to load if the fuses or the boot state differ (another chip or
firmware). While above 902 MHz it checks the `tablet-soc` zone every 2 s and steps down
from 85 °C. `rmmod e7870_cpufreq` returns to 902.2 MHz / 700 mV. `e7870-probe.ko` (same
folder) is the read-only dump used to verify all this.

**Tested on the tablet:** every level measured with a dependent-add loop on CPUs 0/3/4/7
(1144 → 1140–1143, 1586 → 1583–1585 MHz…) and stressed with SHA-256 on all 8 cores
against reference results: 0 errors at every level (1586 MHz for 30 s: 65 °C peak, 45 °C
5 s later). The app's frames got ~30% faster.

### 4.2 Charger: full current from wall chargers (2026-11-30)

**Symptom:** on a wall charger the app said "plugged in but draining" whenever the
screen was on.

**Cause:** the SM5703 charger powers up with `CNTL.AUTOSET` (reg 0x0C bit 4) set. In
that mode the chip picks the input current limit itself, about **700 mA** on the wall
charger here, and ignores `VBUSCNTL` (0x0D). The driver wrote 1650 mA for a DCP and
reported it in sysfs, but that limit never applied. The screen at 90% costs ~670 mA,
which was about the whole 700 mA. The limit takes effect only once AUTOSET is clear
**and** `VBUSCNTL` is written again. Register names and bits come from the mainline-style
driver in `alessandro-fontana/linux-exynos7870` (`include/linux/mfd/sm5703.h`), which
clears AUTOSET for the same reason.

**Fix:** `deploy/sm5703-charger/patch-autoset.py` changes three instructions in the
packaged `sm5703-charger.ko` (its source, `hardware/v2`, is gone). Enabling charging
now also clears AUTOSET, and `VBUSCNTL` is rewritten every 10 s cycle while charging.
`deploy/sm5703-charger/install.sh` installs it over the gtaxllte-drivers copy, which is
kept as a dpkg diversion (`sm5703-charger.ko.distrib`). It loads at the next boot: the
module can't be unloaded while the vibrator holds its LDO.

Measured on the wall charger, screen off, by stepping `VBUSCNTL` with AUTOSET off:

| Input limit | Battery current |
|---|---|
| 1650 / 1300 mA | +1004 / +1020 mA (chip AICL active, `STATUS1` = 0x01: the adapter's own limit) |
| 1000 mA | +883 mA |
| 700 mA | +519 mA (what it was stuck at with AUTOSET on) |
| 500 mA | +309 mA |

Useful status bits: `STATUS1` (0x08) bit 0 = AICL active, bit 3 = input current limit
reached; `STATUS3` (0x0A) bit 0 = charging on; `STATUS5` (0x6B) bit 5 = VBUS OK.

---

## 5. Test results

### 5.1 Wi-Fi (local network, PC ↔ tablet)

| | v4 (25 MHz) | v6 (50 MHz) |
|---|---|---|
| Download to tablet | 0.8–1.4 MB/s | **1.6–2.6 MB/s** |
| Upload from tablet | 0.03 MB/s | **0.11–0.45 MB/s** |
| Ping | 1–190 ms spikes (power-save) | ~1 ms |

Stable under 100+ MB of sustained transfers. Upload is still slow compared to download:
the QCA9377 SDIO driver (`ath10k_sdio`) has a weak transmit path; pinning the bitrate
didn't help either. The next step would be SDR50/SDR104 bus modes, which need 1.8 V
signalling set up in the device tree.

### 5.2 CPU deep sleep (c2)

| Setup | Result |
|---|---|
| v5, no PMU driver | Core enters power-down and never wakes → hung core, reboot needed |
| v6, one core enabled | Never used: the core always owns the hrtimer broadcast, so it can't sleep (by design) |
| v6, CPUs 4–7 | Stable under heavy Wi-Fi traffic, thousands of sleeps per core |
| v6, CPUs 1–7 | Stable under heavy Wi-Fi traffic; idle cores spend most of their time powered off |
| v6, CPUs 0–7 | **Froze the whole tablet** during a large Wi-Fi upload |

So CPU 0 stays in `WFI`. It is the core that handles every device interrupt (SD card,
eMMC, Wi-Fi: `dw-mci` IRQs 42–44 all land on CPU 0). The likely cause is a race between
those interrupts and the power-down that Samsung's kernel handles with extra
"early wake-up" logic. Possible fixes: move device IRQs off CPU 0, add the MCT always-on
timer, or port more of Samsung's `exynos-powermode.c`.

### 5.3 Battery current

Measured with the fuel gauge (`/sys/class/power_supply/sm5703-battery/current_now`):

| State | Net battery current (on the PC's USB port) |
|---|---|
| Backlight on (level 160/255) | −226 mA (draining) |
| Backlight off | +202 mA (charging) |

The backlight is ~430 mA, by far the biggest consumer; the app now switches it off after
an idle timeout (default 1 min).

On the wall charger before the AUTOSET fix (4.2), i.e. with a ~700 mA input:

| State | Net battery current |
|---|---|
| Screen on, backlight 230/255, 1586 MHz, UI idle | −181 mA |
| Screen off, 1586 MHz | +490 mA |
| Screen off, 546 MHz | +521 mA |

So the screen at 90% costs ~670 mA; 1586 vs 546 MHz costs only ~30 mA when idle.

**Not measured yet:** the gain from deep sleep. While the tablet is charging, the charger
holds the battery current at its own limit, so changes in the tablet's load don't show
(deep sleep on/off read 249 vs 249 mA). It needs a measurement **unplugged**.

---

## 6. Rolling back

| To undo | Do |
|---|---|
| Deep sleep only | `sudo systemctl disable --now cpu-deep-idle` then reboot (it boots disabled). |
| Whole kernel | Download mode: `sudo systemctl reboot --reboot-argument=download` (or Power + Volume Down + Home). There is no older Debian image any more: reflash v6 with `heimdall flash --BOOT native-linux/install/SM-T585-rev7-debian-boot-v6-cpupm.img`, or go back to Android by flashing the stock firmware in `tablet-kernel/stock/` (AP/BL/CP/CSC). |
| A stuck tablet | Hold **Power + Volume Down ~10 s**. It boots with deep sleep disabled, then `cpu-deep-idle.service` enables CPUs 1–7. |
| CPU speed | `sudo rmmod e7870_cpufreq` (back to 902 MHz now); `sudo rm /etc/modules-load.d/e7870-cpufreq.conf` to stop loading it at boot. A tablet that hangs after a speed change: hold Power to reboot; the module starts at 902 MHz. |
| Charger patch | `sudo rm /usr/lib/modules/6.18.65/updates/gtaxllte/sm5703-charger.ko && sudo dpkg-divert --rename --remove /usr/lib/modules/6.18.65/updates/gtaxllte/sm5703-charger.ko && sudo depmod -a 6.18.65`, then reboot. |
| The app | `sudo systemctl disable --now assistant` then start the console services (see `docs/assistant-app.md`). |

---

## 7. Files

```
native-linux/hardware/v4-cpupm/             ← current kernel
  build.sh, make-image.sh, options.config
  exynos7870-cpupm.patch              2.2 (Kconfig + Makefile + driver)
  dt-idle-default-off.patch
  v4-cpupm.dts/.dtb                   3
  obj/                                build output
native-linux/install/
  SM-T585-rev7-debian-boot-v6-cpupm.img + boot-v6-cpupm.sha256 + flash-boot-v6-cpupm.log
  sdio50/initramfs.cpio.gz            the initramfs packed into the image
  drivers/                            gtaxllte-drivers 1.8 .deb + its source
native-linux/hardware/boot.config           base kernel config (build.sh adds options.config)
native-linux/toolchain/                     GCC 15 cross compiler used by build.sh
native-linux/package_recovery.py, verify_recovery.py   image packer / checker
stock/                                Samsung stock firmware (Android restore) + boot.img template
native-linux/linux-6.18.65/drivers/soc/samsung/exynos7870-cpupm.c   the driver
debian-tablet/deploy/cpu-deep-idle.service                    section 4
debian-tablet/deploy/exynos7870-cpufreq/                      4.1 (e7870-cpufreq.c, e7870-probe.c, build.sh)
```
