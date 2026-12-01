#!/bin/sh
# Install Tailscale as a background service on the tablet.
#   scripts/install-tailscale.sh            download on this PC, copy over, install
#   TS_VERSION=1.104.7 scripts/install-tailscale.sh
#
# - The static arm64 build is downloaded here (checksum-verified) and copied over SSH,
#   so the tablet needs no apt repo.
# - The kernel has no TUN device, so tailscaled runs with --tun=userspace-networking.
#   Incoming connections (SSH into the tablet etc.) work as usual; outgoing ones go
#   through tailscaled: SSH uses `tailscale nc` (added to ~/.ssh/config), other
#   programs can use the SOCKS5/HTTP proxy on localhost:1055.
# - The tablet user becomes tailscaled's operator and can manage it from the CLI.
set -eu
cd "$(dirname "$0")/.."
HOST=${DECK_HOST:-tablet}
VER=${TS_VERSION:-1.104.7}
TGZ=tailscale_${VER}_arm64.tgz
CACHE=${XDG_CACHE_HOME:-$HOME/.cache}/assistant-tailscale
mkdir -p "$CACHE"

if [ ! -f "$CACHE/$TGZ" ]; then
    echo "downloading $TGZ"
    curl -fSL -o "$CACHE/$TGZ.part" "https://pkgs.tailscale.com/stable/$TGZ"
    mv "$CACHE/$TGZ.part" "$CACHE/$TGZ"
fi
want=$(curl -fsSL "https://pkgs.tailscale.com/stable/$TGZ.sha256")
have=$(sha256sum "$CACHE/$TGZ" | cut -d' ' -f1)
[ "$want" = "$have" ] || { echo "checksum mismatch for $TGZ" >&2; rm -f "$CACHE/$TGZ"; exit 1; }

scp -q "$CACHE/$TGZ" "$HOST":/tmp/tailscale.tgz

# SSH to tailnet devices through tailscaled (no TUN on this kernel).
ssh "$HOST" 'mkdir -p ~/.ssh && chmod 700 ~/.ssh && touch ~/.ssh/config && chmod 600 ~/.ssh/config
grep -q "assistant: tailscale" ~/.ssh/config || cat >>~/.ssh/config <<EOF

# assistant: tailscale (userspace networking, so connect through tailscaled)
Host *.ts.net 100.*
    ProxyCommand /usr/bin/tailscale nc %h %p
EOF'

# -t so sudo can ask for the password on your terminal.
ssh -t "$HOST" 'sudo sh -c "
    set -e
    cd /tmp && rm -rf tailscale-install && mkdir tailscale-install && cd tailscale-install
    tar xzf /tmp/tailscale.tgz --strip-components=1
    install -m 0755 tailscale /usr/bin/tailscale
    install -m 0755 tailscaled /usr/sbin/tailscaled
    install -m 0644 systemd/tailscaled.service /etc/systemd/system/tailscaled.service
    printf \"PORT=41641\nFLAGS=\\\"--tun=userspace-networking --socks5-server=localhost:1055 --outbound-http-proxy-listen=localhost:1055\\\"\n\" >/etc/default/tailscaled
    cd /tmp && rm -rf tailscale-install /tmp/tailscale.tgz
    systemctl daemon-reload
    systemctl enable tailscaled.service
    systemctl restart tailscaled.service
    for i in 1 2 3 4 5 6 7 8 9 10; do [ -S /run/tailscale/tailscaled.sock ] && break; sleep 1; done
    tailscale set --operator=$(id -un)
"'
ssh "$HOST" 'tailscale version | head -1; tailscale status 2>&1 | head -3'
echo "tailscaled is enabled at boot. To connect a new tablet to your tailnet, run: ssh -t $HOST tailscale up"
