#!/bin/sh
# Install the T3 Code bridge on this PC (the one running T3 Code), so the tablet's
# T3 module can reach it over SSH: ssh <pc> assistant-t3-bridge projects
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$HOME/.local/bin"
install -m 755 "$here/t3-bridge" "$HOME/.local/bin/assistant-t3-bridge"
echo "installed $HOME/.local/bin/assistant-t3-bridge"
"$HOME/.local/bin/assistant-t3-bridge" projects >/dev/null && echo "bridge works (T3 Code reachable)"
