#!/bin/sh
# Install Sloppy Link on this PC: what Sloppy Deck and Ask Sloppy on the tablet talk to.
#   scripts/install-link.sh           controls, stats and the assistant (needs `claude` signed in)
#   scripts/install-link.sh --voice   also speech recognition (about 850 MB, runs on this PC)
# The tablet reaches it with its existing SSH key; nothing listens on the network.
set -eu
cd "$(dirname "$0")/.."
DIR=$HOME/.local/share/sloppy-link
mkdir -p "$DIR" "$HOME/.local/bin" "$HOME/.config/sloppy-link"
install -m 0644 pc/sloppy_link.py "$DIR/sloppy_link.py"
if [ "${1:-}" = "--voice" ]; then
    command -v uv >/dev/null || { echo "voice needs uv: https://docs.astral.sh/uv/" >&2; exit 1; }
    [ -x "$DIR/venv/bin/python" ] || uv venv -q --python 3.12 "$DIR/venv"
    uv pip install -q --python "$DIR/venv/bin/python" "faster-whisper>=1.1,<2"
    echo "downloading the speech model"
    "$DIR/venv/bin/python" -c 'from faster_whisper import WhisperModel; WhisperModel("small", device="cpu", compute_type="int8")'
fi
cat >"$HOME/.local/bin/sloppy-link" <<'SH'
#!/bin/sh
D=$HOME/.local/share/sloppy-link
[ -x "$D/venv/bin/python" ] && exec "$D/venv/bin/python" "$D/sloppy_link.py"
exec python3 "$D/sloppy_link.py"
SH
chmod 0755 "$HOME/.local/bin/sloppy-link"
[ -e "$HOME/.config/sloppy-link/commands.json" ] || echo '{}' >"$HOME/.config/sloppy-link/commands.json"
echo '{"id":1,"op":"hello"}' | "$HOME/.local/bin/sloppy-link" | python3 -c '
import json, sys
r = json.load(sys.stdin)["ok"]
print("installed on %s: %d apps, %d commands, assistant %s, voice %s" % (r["host"], len(r["apps"]), len(r["commands"]), "ready" if r["assistant"] else "missing (install Claude Code)", "ready" if r["voice"] else "off"))'
