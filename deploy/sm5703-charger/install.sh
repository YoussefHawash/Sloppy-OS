#!/bin/sh
# Install the patched SM5703 charger module (AUTOSET off, see patch-autoset.py).
#   deploy/sm5703-charger/install.sh
#   DECK_HOST=user@ip deploy/sm5703-charger/install.sh
# The packaged module (gtaxllte-drivers) is kept as a dpkg diversion
# (sm5703-charger.ko.distrib), so a package upgrade won't silently undo this.
# Takes effect at the next boot: the module can't be unloaded while the
# vibration motor holds its LDO.
set -eu
cd "$(dirname "$0")"
HOST=${DECK_HOST:-tablet}
KO=/usr/lib/modules/6.18.65/updates/gtaxllte/sm5703-charger.ko
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# The original: the diverted copy if this already ran once, else the packaged one.
ssh "$HOST" "cat $KO.distrib 2>/dev/null || cat $KO" >"$tmp/original.ko"
python3 ./patch-autoset.py "$tmp/original.ko" "$tmp/sm5703-charger.ko"
scp -q "$tmp/sm5703-charger.ko" "$HOST":/tmp/sm5703-charger.ko

# -t so sudo can ask for the password on your terminal.
ssh -t "$HOST" "sudo sh -c '
    set -e
    dpkg-divert --local --rename --divert $KO.distrib --add $KO >/dev/null
    install -m 0644 /tmp/sm5703-charger.ko $KO
    rm -f /tmp/sm5703-charger.ko
    depmod -a 6.18.65
    echo installed; sha256sum $KO
'; sudo -k"
