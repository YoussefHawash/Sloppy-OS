# SM-T585 kernel and boot files

The `native-linux/` directory contains the board-specific changes against
Linux 6.18.65 for the Samsung Galaxy Tab A 10.1 LTE (`gtaxllte`). See the
[kernel notes](../docs/kernel.md) for the history of the v6 boot image and
the changes installed on Debian.

## Build the kernel

On a Linux build host, install an AArch64 GNU cross toolchain, `make`, `bc`,
`bison`, `flex`, and the usual Linux kernel build dependencies. Run from the
repository root:

```sh
cd kernel/native-linux
curl -fLO https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.18.65.tar.xz
tar -xJf linux-6.18.65.tar.xz
for change in hardware/v4-cpupm/*.patch; do
    patch --batch --fuzz=0 -d linux-6.18.65 -p1 < "$change" || exit 1
done
sh hardware/v4-cpupm/build.sh
```

The kernel is written to `hardware/v4-cpupm/obj/arch/arm64/boot/Image`.
Set `CROSS_COMPILE` and `CC` to select a different compiler, for example
`CROSS_COMPILE=aarch64-linux-gnu- CC=aarch64-linux-gnu-gcc-15`.
The patches include CPU idle support, MMC power sequencing used by Wi-Fi,
and audio driver work. The v4-cpupm configuration leaves the audio drivers
disabled.

## Package a boot image

The packer uses the original SM-T585 boot header and DTBH table. Supply the
stock `boot.img` and extracted DTBH blob as `kernel/stock/boot.img` and
`kernel/stock/stock-components/dt`. Also supply a gzipped `newc` initramfs
with `INITRAMFS=/path/to/initramfs.cpio.gz`. The shipped `initramfs/init`
shows the layout and checks it expects. The ramdisk needs AArch64 BusyBox,
the matching thermal, ADC and touchscreen modules, Wi-Fi firmware, and the
target Debian root filesystem UUID in `/etc/root-uuid`.

With `dtc`, `fdtget`, and Python 3 installed, run from `kernel/native-linux`:

```sh
INITRAMFS=/path/to/initramfs.cpio.gz sh hardware/v4-cpupm/make-image.sh
```

The script writes `install/SM-T585-rev7-debian-boot-v6-cpupm.img` and verifies
its layout. Use a new output filename as the optional argument for subsequent
builds. The repository also carries the Debian driver package's helper sources
under `install/drivers/`. Its packaging recipe expects the older `hardware/v2`
module outputs and Bluetooth firmware. The stock firmware, existing ramdisk,
compiled modules, and boot image are local build inputs or outputs.
