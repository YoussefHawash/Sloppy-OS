#!/bin/sh
# Downloads Debian 13 (trixie) arm64 fontconfig libraries for linking, checking
# each package against the SHA-256 in the signed-by-release Packages index.
set -eu
SYSROOT=${DECK_SYSROOT:-$HOME/.local/share/spotify-deck-sysroot}
DL=$(mktemp -d)
trap 'rm -rf "$DL"' EXIT
curl -sSfL https://deb.debian.org/debian/dists/trixie/main/binary-arm64/Packages.xz | xz -d >"$DL/Packages"
for pkg in libfontconfig1 libfontconfig-dev libfreetype6 libexpat1 libpng16-16t64 libbrotli1 zlib1g libbz2-1.0; do
    awk -v p="$pkg" 'BEGIN{RS=""} $0 ~ "(^|\n)Package: " p "\n" {
        match($0, /Filename: [^\n]+/); f=substr($0, RSTART+10, RLENGTH-10)
        match($0, /SHA256: [^\n]+/);   s=substr($0, RSTART+8, RLENGTH-8)
        print s, f; exit }' "$DL/Packages"
done | while read -r sha file; do
    curl -sSfL "https://deb.debian.org/debian/$file" -o "$DL/pkg.deb"
    echo "$sha  $DL/pkg.deb" | sha256sum -c --quiet -
    mkdir -p "$SYSROOT" && dpkg-deb -x "$DL/pkg.deb" "$SYSROOT"
    echo "ok  $file"
done
