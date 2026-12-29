# Sloppy Web

A personal web app the tablet serves in the background, next to the assistant app. Open
**http://theta-assistant/** on any device signed in to the tailnet. It isn't public, and the
home Wi-Fi can't reach it: the server listens on loopback and `tailscale serve` carries it.

| Module | What it does | Where the data comes from |
|---|---|---|
| News | Headlines, live channels, market heatmaps | Outlets' RSS feeds (Google News for CNN, MS NOW, AP, Reuters), YouTube, TradingView's scanner |
| Grad Atlas | Study-abroad plan, programs, scholarships and saved list | One JSON file the deploy script makes from the Grad Atlas project; not in this repository |
| Space | Satellites, night sky, launches, space news | CelesTrak, Launch Library 2, NOAA SWPC, APOD, space news feeds |
| Smart Home | Lights on and off; open Spotify, sleep, wake and SSH for every tailnet device | The tablet app's light and device code, through `sloppy-home.service` |
| Goals | Goals with steps, due dates, areas and notes | The tablet's own database |

TradingView's scanner and YouTube's channel pages are not official APIs. If the heatmap or the
"Live" markers stop working, look there first (`modules/news/backend.py`, `feeds.py`).

## Deploy

```sh
scripts/deploy-web.sh       # runs the tests, copies web/, restarts, prints the address
```

`web/local.env` (not in Git) holds `ATLAS_DIR=/path/to/grad-atlas`, the folder with its `data.js`,
`more.js` and so on. Each deploy turns them into `atlas.json` (`deploy/atlas-data.mjs`), so edits
there show up here. Only the first run, or a changed service file, needs the sudo password.

```sh
ssh tablet sudo systemctl stop sloppy-web.service    # also: start, restart (no password)
ssh -t tablet sudo journalctl -u sloppy-web -f       # logs
```

On the tablet: code in `/srv/sloppy-web/app`, the Grad Atlas content in `/srv/sloppy-web/content`, and the
database, 14 daily backups and the download cache in `/var/lib/sloppy-web`.

## Run it on a PC

```sh
SLOPPY_WEB_STATE=/tmp/sloppy-web PORT=8099 python3 web/server.py   # http://127.0.0.1:8099
python3 -B -m unittest discover web/tests
```

## How it works

- `core.py` is the server: Python's standard library only, nothing to install. No build step for the pages.
- Sources are fetched when a page asks, never on a timer, so an unused site costs no work. Old values
  show while a refresh runs and survive restarts (`Cache`).
- The tablet's Wi-Fi driver only sends about 130 kB/s, so the browser does
  as much as it can. Page files live under `/v/<version>/` and are downloaded once per version; use
  relative imports to stay inside it. `quick()` in `lib.js` shows the last answer while a new one loads.
- Pictures go from the outlet straight to the browser. `SIZES` in `lib.js` asks each outlet for a small
  version; add a line there when a new source sends large ones.
- The browser also does the maths: SGP4 for all ~17,000 satellites, pass predictions, star positions.
- The service has its own throw-away user, no access to `/home`, and low CPU priority.
- Requests are only answered for the tablet's own names, and changes need a header other sites can't send.

## Smart Home

The web server has no keys and can't read `/home`. `sloppy-home.service` can: it runs
`assistant home-bridge` (`src/modules/smarthome/bridge.rs`), the light and device code of the tablet app's Deck,
with the same settings in `~/.config/assistant`. The server may only open its socket, which accepts a
few fixed actions on devices that are already configured. The lights are connected only while a page
that shows them is open. After changing the Rust side run `scripts/deploy.sh`.

## Adding a module

1. `modules/<id>/module.json`: `{"name", "description", "icon", "order"}`. Icons are in `static/lib.js`.
2. `modules/<id>/index.js`: `export default { tabs, mount({view, right, tab, ctx}), widgets({card, ctx}) }`.
   `mount` fills the page and returns a cleanup function; `widgets` (optional) adds cards to Home.
3. Optional `style.css`, and `backend.py` with `setup(app)`: `@app.route("GET", "things")` answers
   `/api/<id>/things`; use `app.cache.get(key, seconds, fn)` for downloads and `app.store` for data.

It then shows in the sidebar and in Settings after a deploy.
