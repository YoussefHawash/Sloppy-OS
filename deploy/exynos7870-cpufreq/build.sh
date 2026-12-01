#!/bin/sh
# Build e7870-cpufreq.ko (and the read-only e7870-probe.ko) against the tablet's
# kernel tree (~/Downloads/tablet-kernel/native-linux, the v4-cpupm build).
set -eu
cd "$(dirname "$0")"
K=${TABLET_KERNEL:-$HOME/Downloads/tablet-kernel/native-linux}
T=$K/toolchain/root/usr
export LD_LIBRARY_PATH="$T/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
make -C "$K/linux-6.18.65" O="$K/hardware/v4-cpupm/obj" ARCH=arm64 \
    CROSS_COMPILE="$T/bin/aarch64-linux-gnu-" CC="$T/bin/aarch64-linux-gnu-gcc-15" \
    M="$PWD" KBUILD_MODPOST_WARN=1 KBUILD_EXTRA_SYMBOLS="$K/hardware/v4-cpupm/obj/vmlinux.symvers" modules
ls -l e7870-cpufreq.ko
