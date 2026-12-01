#!/bin/sh
# Rebuild the v6 BOOT image from this candidate: kernel (build.sh), device tree
# (v4-cpupm.dts) and the initramfs taken unchanged from the flashed boot-v4 image.
set -eu
cd "$(dirname "$0")/../.."
c=hardware/v4-cpupm
dtc -q -I dts -O dtb -o "$c/v4-cpupm.dtb" "$c/v4-cpupm.dts"
out=${1:-install/SM-T585-rev7-debian-boot-v6-cpupm.img}
ramdisk=${INITRAMFS:-install/sdio50/initramfs.cpio.gz}
mkdir -p "$(dirname "$out")"
python3 package_recovery.py --partition boot "$c/obj/arch/arm64/boot/Image" \
    "$ramdisk" "$c/v4-cpupm.dtb" "$out"
python3 verify_recovery.py --partition boot "$out" "$c/obj/arch/arm64/boot/Image" \
    "$ramdisk" "$c/v4-cpupm.dtb"
