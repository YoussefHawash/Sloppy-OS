#!/bin/sh
# Build and install the lock-order patch; takes effect after reboot.
# Python needs pyelftools and keystone-engine; set PYTHON to a prepared venv.
set -eu
cd "$(dirname "$0")"
HOST=${DECK_HOST:-tablet}
KO=/usr/lib/modules/6.18.65/updates/gtaxllte/sm5703-fuelgauge.ko
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
ssh "$HOST" "cat $KO.distrib 2>/dev/null || cat $KO" > "$tmp/original.ko"
"${PYTHON:-python3}" ./patch-lock-order.py "$tmp/original.ko" "$tmp/patched.ko"
scp -q "$tmp/patched.ko" "$HOST":/tmp/sm5703-fuelgauge-fixed.ko
ssh -t "$HOST" "sudo sh -c '
 set -e
 dpkg-divert --local --rename --divert $KO.distrib --add $KO
 install -m 0644 /tmp/sm5703-fuelgauge-fixed.ko $KO
 depmod -a 6.18.65
 echo Installed. Reboot to load the fixed module.
'"
