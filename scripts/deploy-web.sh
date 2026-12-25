#!/bin/sh
# Install or update Sloppy Web (web/) on the tablet.
#   scripts/deploy-web.sh                       test, copy, restart
#   ATLAS_DIR=/path/to/grad-atlas scripts/...   also update the Grad Atlas content (needs node)
# Smart Home needs a tablet app that knows `home-bridge`, so run scripts/deploy.sh first.
# The first run (or a changed service file) asks for the tablet's sudo password; later
# ones don't. web/local.env, kept out of Git, can set ATLAS_DIR and DECK_HOST.
set -eu
cd "$(dirname "$0")/.."
[ -f web/local.env ] && . ./web/local.env
HOST=${DECK_HOST:-tablet}

python3 -B -m unittest discover web/tests
atlas=
if [ -n "${ATLAS_DIR:-}" ]; then
    atlas=$(mktemp)
    trap 'rm -f "$atlas"' EXIT
    node web/deploy/atlas-data.mjs "$ATLAS_DIR" >"$atlas" # stops here if the data has gaps
fi

# Root part: only when the service, its rule or the folder isn't in place yet.
units=$(cat web/deploy/sloppy-web.service web/deploy/sloppy-home.service web/deploy/sloppy-web.sudoers | sha256sum | cut -d' ' -f1)
if [ "$(ssh "$HOST" 'cat /srv/sloppy-web/units 2>/dev/null' || true)" != "$units" ]; then
    scp -q web/deploy/sloppy-web.service web/deploy/sloppy-home.service web/deploy/sloppy-web.sudoers "$HOST":/tmp/
    # -t so sudo can ask for the password on your terminal.
    ssh -t "$HOST" "sudo sh -c '
        set -e
        visudo -cqf /tmp/sloppy-web.sudoers
        install -d -o $(ssh "$HOST" id -un) -g $(ssh "$HOST" id -gn) -m 0755 /srv/sloppy-web
        getent group sloppy-home >/dev/null || groupadd --system sloppy-home
        install -m 0644 /tmp/sloppy-web.service /tmp/sloppy-home.service /etc/systemd/system/
        install -m 0440 /tmp/sloppy-web.sudoers /etc/sudoers.d/sloppy-web
        rm -f /tmp/sloppy-web.service /tmp/sloppy-home.service /tmp/sloppy-web.sudoers
        systemctl daemon-reload
        systemctl enable sloppy-web.service sloppy-home.service
        echo $units >/srv/sloppy-web/units
    '"
fi

ssh "$HOST" 'mkdir -p /srv/sloppy-web/content && chmod 755 /srv/sloppy-web/content'
rsync -rtz --delete --chmod=D755,F644 --exclude __pycache__ --exclude tests --exclude deploy --exclude README.md --exclude local.env web/ "$HOST":/srv/sloppy-web/app/
if [ -n "$atlas" ]; then
    rsync -cz --chmod=F644 "$atlas" "$HOST":/srv/sloppy-web/content/atlas.json
fi

# The names it answers to: short name, tailnet name and tailnet address.
ssh "$HOST" 'set -e
name=$(tailscale status --json | python3 -c "import json,sys; s=json.load(sys.stdin)[\"Self\"]; d=s[\"DNSName\"].rstrip(\".\"); print(\",\".join([d.split(\".\")[0], d, *s[\"TailscaleIPs\"]]))")
echo "SLOPPY_WEB_HOSTS=$name" >/srv/sloppy-web/env
# Smart Home helper: part of the tablet app, installed by scripts/deploy.sh.
sudo -n systemctl restart sloppy-home.service
sudo -n systemctl restart sloppy-web.service
for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
    python3 -c "import urllib.request; urllib.request.urlopen(\"http://127.0.0.1:8080/api/modules\", timeout=3)" 2>/dev/null && ok=1 && break
    sleep 1
done
[ "${ok:-}" = 1 ] || { echo "it did not start; see: sudo journalctl -u sloppy-web" >&2; exit 1; }
# Port 80 on the tailnet only. Not Funnel, so nothing is public.
tailscale serve --bg --http=80 http://127.0.0.1:8080 >/dev/null
echo "Sloppy Web is up at http://${name%%,*}/"'
