#!/bin/sh
# Build Linux for the SM-T585 after applying the v4-cpupm patches.
set -eu
cd "$(dirname "$0")/../.."
root=$PWD
candidate=$root/hardware/v4-cpupm
src=$root/linux-6.18.65
obj=$candidate/obj
toolchain=$root/toolchain/root/usr
export ARCH=arm64
if [ -z "${CROSS_COMPILE:-}" ] && [ -x "$toolchain/bin/aarch64-linux-gnu-gcc-15" ]; then
    export LD_LIBRARY_PATH="$toolchain/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    CROSS_COMPILE=$toolchain/bin/aarch64-linux-gnu-
    cc=${CC:-${CROSS_COMPILE}gcc-15}
else
    CROSS_COMPILE=${CROSS_COMPILE:-aarch64-linux-gnu-}
    cc=${CC:-${CROSS_COMPILE}gcc}
fi
export CROSS_COMPILE

cat hardware/boot.config "$candidate/options.config" >"$candidate/boot.config"
make -C "$src" O="$obj" CC="$cc" KCONFIG_ALLCONFIG="$candidate/boot.config" allnoconfig
while IFS= read -r option; do
    grep -Fx "$option" "$obj/.config" || { echo "MISSING: $option" >&2; exit 1; }
done <"$candidate/options.config"
make -C "$src" O="$obj" CC="$cc" -j"${JOBS:-$(nproc)}" Image
