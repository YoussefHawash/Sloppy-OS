#!/bin/sh
# Build against the configured kernel that is actually running on the tablet.
set -eu
cd "$(dirname "$0")"
K=${TABLET_KERNEL:-$HOME/Documents/tablet-kernel/native-linux}
O=${KERNEL_OBJ:-$K/hardware/v7-audio/obj}
T=$K/toolchain/root/usr
export LD_LIBRARY_PATH="$T/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export ARCH=arm64 CROSS_COMPILE=${CROSS_COMPILE:-$T/bin/aarch64-linux-gnu-}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/obj" "$work/mod"
cp Makefile gtaxllte-idle.c "$work/mod/"
cp "$O/.config" "$work/obj/"
make_kernel() {
    make -C "$K/linux-6.18.65" O="$work/obj" CC="${CC:-${CROSS_COMPILE}gcc-15}" -j8 "$@"
}
make_kernel modules_prepare
cp "$O/vmlinux.symvers" "$work/obj/Module.symvers"
make_kernel M="$work/mod" modules
cp "$work/mod/gtaxllte-idle.ko" .
