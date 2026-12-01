#!/bin/sh
# Cross-compile the assistant for the tablet (aarch64, Debian 13 / glibc 2.41).
# Needs: rustup target aarch64-unknown-linux-gnu, zig, cargo-zigbuild, and an
# arm64 sysroot with libfontconfig (see scripts/make-sysroot.sh).
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
SYSROOT=${DECK_SYSROOT:-$HOME/.local/share/spotify-deck-sysroot}
LIBDIR=$SYSROOT/usr/lib/aarch64-linux-gnu
test -e "$LIBDIR/libfontconfig.so" || { echo "missing sysroot: run scripts/make-sysroot.sh" >&2; exit 1; }

export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_SYSROOT_DIR=$SYSROOT
# Debian's fontconfig.pc pulls in freetype2/expat .pc files we don't need just to
# link against the shared library, so use a minimal one.
mkdir -p "$SYSROOT/deck-pkgconfig"
printf 'libdir=/usr/lib/aarch64-linux-gnu\nName: fontconfig\nDescription: fontconfig\nVersion: 2.15.0\nLibs: -L${libdir} -lfontconfig\n' \
    >"$SYSROOT/deck-pkgconfig/fontconfig.pc"
export PKG_CONFIG_LIBDIR=$SYSROOT/deck-pkgconfig
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C target-cpu=cortex-a53 -L $LIBDIR"

cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.41 "$@"
ls -l target/aarch64-unknown-linux-gnu/release/assistant
