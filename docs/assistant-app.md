# Assistant app

`assistant` is the single app that owns the tablet: it starts at boot, draws the whole
screen, and hosts **modules**. Right now: **Deck**, **Ask Sloppy**, **Spotify**, **News**, **Space**, **Terminal**, **Stats**, **T3 Code**, **Settings**. The
command line is one module among others, not the main thing.

It is one Rust program (~2,900 lines incl. UI) with the UI written in
[Slint](https://slint.dev). It uses ~20–50 MB RAM and ~0 % CPU when idle.

---

## 1. Using it

### Home screen
- Big clock + date, and two read-outs under it: Wi-Fi (IP address, or "offline") and battery.
- **Now-playing card**: cover, song, artist, progress, play/pause. Tap the card → Spotify.
- **Modules**: one dark-glass tile per module, tinted with the module's colour.

### Status bar (always on top)
`← Home` (inside a module) · clock · Wi-Fi (red = not connected) · ⚡ when really charging · battery %.

### Deck
Pages of eight big buttons with a music strip below. A button runs one step or a routine of
up to eight, and shows live state: light on/off, PC mic live/muted, CPU, running agents, timer.
- **Pencil** = edit. Tap a button (or an empty slot) to choose its steps, name, icon, or to
  **Move** or **Remove** it. While editing, `+` adds a page and tapping the open page's name
  renames it.
- Steps cover lights, Spotify (controls, volume, playlists), the PC (microphone, sound, lock,
  stats, apps, your own commands), tailnet devices (sleep, wake, open Spotify, SSH in the
  Terminal), tablet pages, timers and pauses.
- Steps run in order. One that fails is reported and the rest still run. After a **Wake** step,
  PC steps wait up to 90 s for the PC. Anything that puts a computer to **sleep** asks first.
- A finished timer lights the screen and plays a short chime.

#### Lights and devices
- Lights are Tuya / Smart Life switches, controlled **directly on the LAN** (no cloud, works
  without internet; the Venus switch speaks Tuya protocol 3.5). A button follows the real
  state, including presses on the wall switch itself. A 2- or 3-gang switch counts as one
  light per button. An unrenamed switch shows as "Light" (rename it in Smart Life and re-run
  the key script). Switches stay connected while the screen is on.
- Adding switches (once per switch, on the PC): the switch must be in the **Smart
  Life** (or Tuya Smart) app. Run `scripts/tuya-keys.py <user-code>` (user code: Smart
  Life → Me → ⚙ → Account and Security → User Code), scan the QR it shows with Smart
  Life, then `scripts/deploy.sh` copies the result (`smarthome-config.json`) to the tablet.
  Re-run it if a switch is reset and paired again (its key changes).
- Devices are the machines on the tailnet. Each offers what is set up for it: **Sleep** /
  **Wake** (`tailscale-power.json`, see [below](#computer-sleep-and-wake)), **Spotify on …**
  (the launcher from `spotify-launch.json` whose `peer` is the device, whose `ssh` matches its
  power config, or whose `name` is the device name) and **SSH to …** (its SSH alias from the
  power config, or its tailnet name if it runs Tailscale SSH).

### Ask Sloppy
Type, or tap the microphone and talk (it stops when you pause; tap again to stop sooner).
Each step it carries out is listed with its real result. It can also propose a button or a whole
Deck page, which you add with a tap. It can only name steps the Deck has; the tablet checks every
one, and sleep and PC commands wait for **Go ahead**.

Speech is recognised on the PC (Whisper, not sent anywhere). Your words and the current state
(names of lights, devices, playlists, PC apps, the song, and T3 task titles) go to Claude through
the PC's signed-in Claude Code, and count toward that plan's usage. The PC has to be awake.

### Sloppy Link (the PC side of both)
On the PC: `scripts/install-link.sh --voice` (without `--voice`: no speech recognition). The
tablet starts it over its existing SSH login; nothing listens on the network. On the tablet,
`~/.config/assistant/link.json`:

```json
{"name": "PC", "ssh": "t3-pc", "peer": "<the PC's Tailscale name>"}
```

Settings on the PC, in `~/.config/sloppy-link/`:
- `commands.json`: commands the Deck may run, e.g. `{"Run tests": "cd ~/project && cargo test"}`.
- `config.json` (optional): `{"model": "sonnet", "voice_model": "small"}`.

Media and sound use WirePlumber; lock uses GNOME. Screenshots and keyboard shortcuts are not
included: GNOME on Wayland doesn't let a background program do either.

### Spotify (remote control, full screen)
The tablet **controls** Spotify; the music plays on your phone, PC or speaker.
The page is **full screen** (no status bar): a round **home** button top-left, and
battery + clock in the library panel's corner. The background behind the player is a
**blurred copy of the current album cover**, and the page and panel colours are picked
from the cover, so the whole page changes colour with each song.
- Left: device bar (tap → choose where to play), cover, song, seek bar, shuffle /
  previous / **white play button** / next / repeat (a green dot = on), volume (if the
  device allows it).
- Right, frosted panel: **Your library** (first tile = Liked Songs). Tap a playlist →
  **its songs, newest added first** (title, artists, length, playing song in green),
  **Play** button, back arrow. Tap a song → plays from there **in the order shown**,
  so next/previous follow the list.
- Buttons Spotify doesn't allow right now (e.g. "previous" on the first track) are dimmed.
- If nothing is active, Play wakes the device you used last.
- Tap **Lyrics** to show the current song’s lyrics beside the player. When timing is
  available, Live Lyrics scrolls with playback, highlighting the current line and
  keeping earlier and upcoming lines in view. **Full text** shows the scrollable transcript.
  The tablet sends the track title, artist, album and duration to LRCLIB when the lyrics
  view is open. Lyrics availability varies by song.

#### Open Spotify on another device

Tap the device bar, then tap a host under **Open Spotify over SSH**. This opens the app
without starting or moving playback. To play on that device, choose it under **Play on**
after it appears in Spotify Connect. Tap **Refresh** if Spotify is still starting.

Add SSH launchers to `~/.config/assistant/spotify-launch.json` on the tablet. Each launcher
needs a reachable SSH host, key-based login from the tablet, a verified host key in
`~/.ssh/known_hosts`, and a command that opens Spotify in a signed-in desktop session.
The picker reloads this file each time it opens.

```json
[
  {
    "name": "PC",
    "ssh": "t3-pc",
    "command": "XDG_RUNTIME_DIR=/run/user/$(id -u) systemd-run --user --collect --wait --quiet -p KillMode=process /usr/bin/gtk-launch spotify_spotify"
  }
]
```

The example uses the PC’s existing SSH alias and Snap desktop entry. Keep
`-p KillMode=process`: `gtk-launch` exits as soon as it has started the app, and without
it systemd ends the unit by killing everything in it, Spotify included. The command needs
someone logged in to the PC’s desktop. At the login screen it fails with
`cannot open display`. On Linux, use
`spotify` as the desktop entry for a native install or `com.spotify.Client` for Flatpak.
For other platforms, set `command` to the launch command for that device.

### News
- **Top** has the biggest story, the world, and a column each for US politics, tech and space. Every
  subject also has a tab of its own; **World** can be narrowed to a region.
- The same story in several outlets is shown once ("17 outlets"). Stories rank by how many outlets
  report them, how new they are and how high the outlets put them.
- **Tap a story** to read it on the tablet, and pick another outlet at the right to read its version.
  Politico, The Hill, the New York Times, the Washington Post, the Wall Street Journal, Sky News,
  the Times of India and Phys.org don't let the app read their pages, and AP, Reuters, CNN and MS NOW
  come as headlines only. For those, **Open on the PC** opens the page through
  Sloppy Link.
- **Live TV** shows which channels are live on YouTube. A tap plays one on the PC: the tablet has no
  browser and no sound.
- **On air** shows one story after the other, full screen. Tap the sides to step, the middle to read.
  It keeps the screen on, and ends after 2 hours.

Feeds are asked every 10 minutes while the page is open, never while it is closed. The last news stays
in `~/.cache/assistant/news`, pictures for 3 days. The app says what it is ("personal feed reader")
instead of posing as a browser. Add or remove feeds in `src/modules/news/sources.rs`.

### Space
Three tabs. Drag a picture to look around, tap things to choose them, `-` / `+` to zoom.
- **Satellites**: a globe with the brightest satellites, the space stations, Starlink, GPS or the
  geostationary ring, each where it is right now. Real time, or 1 or 10 minutes per second. The
  chosen one shows its orbit, height, speed and its next passes over your place. **Visible**
  means it is in sunlight while your sky is dark; the next visible pass is listed first.
- **Night sky**: stars, constellations, the Moon (with its phase), planets and bright satellites.
  The slider covers 12 hours either way. The list says when each planet is highest tonight and
  which satellites to look for; tap one to jump to that moment and look that way.
- **Launches**: a countdown to the next launch, then the ones after it, in your local time.

The place is Cairo. For another one, put this in `~/.config/assistant/space.json` and restart the app:
`{"name": "Aswan", "lat": 24.09, "lon": 32.9}`

Orbits come from CelesTrak (kept 6 hours) and launches from Launch Library 2 (kept 1 hour), in
`~/.cache/assistant/space`. Both block clients that ask too often, so don't shorten those times.
Without internet it goes on with what it has. Neither service is told your place: passes and the
sky are worked out on the tablet. Nothing is downloaded or drawn while the page is closed.

### Terminal
A real `bash -l` login shell (as `theta`) with its own on-screen keyboard:
- `Shift` once = one capital, twice = caps lock · `Ctrl` / `Alt` apply to the next key
  (Ctrl+C, Ctrl+D…) · arrows / Backspace / Del repeat when held · `⌨` hides the keyboard.
- Swipe up/down on the text to scroll back (5,000 lines); typing jumps back to live.
- Colours, bold, inverse, full-screen programs (`top`, `nano`, `htop`, `tmux`) work.
- The shell keeps running when you go Home. If it exits: **Start a new shell**.

### Stats
Sidebar with 8 sections; drag to scroll a section (no fling). Charts: 2 min of 1 s
samples (screen on) and 2 h of 30 s samples (kept **also while the screen is off**).
- **Overview**: CPU, memory, battery, SoC temperature, Wi-Fi, disk tiles with sparklines (tap → section) + system facts.
- **CPU**: usage chart (total / kernel+IRQ / I/O wait), per-core bars, per-core cpuidle
  residency (running / WFI / cpu-sleep; CPU0 shows "deep off"), user/kernel/IRQ/idle split,
  load, context switches, interrupts, forks, 2 h CPU chart.
- **Memory & disk**: RAM chart and split, meminfo details, filesystems, eMMC throughput
  and busy %, totals since boot.
- **Battery**: level, current, power, time-left estimate (7300 mAh pack), current chart,
  2 h level and average-current charts (shows screen-off drain), charger details.
- **Network**: traffic chart, SSID/signal/freq/channel/rate/IP/gateway/DNS/MAC, totals,
  drops, errors, Bluetooth, signal chart (nmcli every 10 s, only while open).
- **Temperature**: 4 thermal zones vs trip point, 2 min and 2 h charts.
- **Processes**: top 14 by CPU or memory (read only while open).
- **Device**: model, OS, kernel, CPU, RAM, storage, display, boot time; this app's stats.

### Tailscale background service

Run `scripts/install-tailscale.sh` from the PC to install the checksum-verified arm64
build and enable `tailscaled.service` at boot. To join the tailnet on a new install,
run `ssh -t tablet tailscale up` and open the login URL it prints. The installer
sets the tablet user as the Tailscale operator so they can manage it from the CLI.

The tablet kernel has **no TUN**, so the service uses `--tun=userspace-networking`.
Outgoing tailnet SSH uses `ProxyCommand /usr/bin/tailscale nc %h %p` from the tablet's
`~/.ssh/config`. The service also provides a SOCKS5/HTTP proxy on `localhost:1055`
for clients such as T3 Code. The Deck reads the tailnet device list via
`tailscale status --json`.

### T3 Code

The tablet controls a T3 Code environment running on another computer.

1. On the host, enable **Network access** in T3 Code under **Settings → Sharing & access** and create a pairing link. For a headless host, run `t3 up --lan` and then `t3 pair`.
2. Open **T3 Code** on the tablet, tap the environment selector, and choose **Add environment**. Enter a name and the **Pairing URL** shown on the host. Use an address the tablet can reach over the LAN or Tailscale. Tailnet addresses use the tablet’s local Tailscale proxy.
3. Choose a project and open or start a thread. The sidebar groups threads by status,
   and its top-left button collapses it. Tap any category to hide or show its threads. A message sent to a busy thread queues for its
   next turn. Open a thread in **Needs input** and tap **Review request** to answer
   the agent's questions or review an approval and choose a response. Use an
   official T3 client for secure secret and account-linking requests.

Tap the model chip to pick a model and its reasoning effort when supported. Expand a
**Reasoning** or **Activity** row in chat to see the turn’s reported work and tool images.
Chat also displays image attachments.
Open **Usage limits** from the ring icon to see remaining session and weekly quota for
providers that report it. In the composer, **Return** adds a line and the arrow sends.

The tablet uses T3's HTTP API and WebSocket RPC. It polls while the page is open and
the screen is on. Paired sessions are saved in `~/.config/assistant/t3.json` with file
mode `0600`. Environments configured with the old SSH helper need to be paired once.
To replace an expired session, add the environment again with the same name and a fresh
pairing link.

### Settings
Three panels: **Display** (brightness, screen-off timeout: 30 s, 1 min, 2 min, 5 min,
never) · **System** (Wi-Fi network and IP, tap → network list; battery detail, incl.
"plugged in but draining") · **Power** (Screen off; Restart… and Power off… open the
power menu, so the tablet never turns off from a single stray tap).

Tap **Wi-Fi** to scan nearby networks. Select a network, enter its password with the
touch keyboard if prompted, and tap **Connect**. Settings shows the connected network
and its IP address. NetworkManager manages saved connections.

### Hardware buttons
| Button | What it does |
|---|---|
| **Power**, short press | Screen off / on |
| **Power**, hold ~1.2 s | Power menu (Power off / Restart / Cancel) |
| **Home** | Wakes the screen and goes to the home screen (closes menus) |
| **Volume up / down** | Spotify volume ±5 % on the device that's playing (repeats when held). Shows an overlay; works with the screen off without waking it. Presses are combined into one request 350 ms after the last one. If the device doesn't allow remote volume (e.g. an iPhone), the overlay says so. |

All four come from the `gpio-keys` input device (`/dev/input/event0`; codes 116, 172, 115, 114).
Test without touching the tablet: `ssh tablet assistant key home|volup|voldown|power [hold_ms]`.

### Screen and power button
- With [automatic suspend](../deploy/gtaxllte-idle/README.md) enabled, the
  two-minute countdown starts when the screen goes dark. If the display timeout
  is **Never**, press **Power** to start it. The tablet stays awake while plugged in.
- During suspend, press **Power** briefly to wake the tablet. SSH and remote
  controls are unavailable until Wi-Fi reconnects, which can take 20–30 seconds.
- Screen turns off after the timeout (default **1 min**). Touching the screen does
  **not** wake it (touches are ignored while it's off); wake it with **Home** or **Power**.
- **Power button short press** = screen off/on. **Hold ~1.2 s** = power menu
  (Power off / Restart / Cancel).
- While the screen is off the app draws nothing, stops polling Spotify and stops
  redrawing the terminal: **0 CPU**.

---

## 2. How it works

```
                    ┌──────────────── assistant (one process) ────────────────┐
 /dev/input/event1 ─┤ touch  ─┐                                                │
 /dev/input/event0 ─┤ power  ─┼─► platform (event loop, screen power) ─► Slint │
                    │         │        ▲                     │ software      │
                    │         │        │ invoke_from_event_loop  renderer      │
                    │  modules: spotify (worker thread + HTTP) │               │
                    │           terminal (pty + reader thread) ▼               │
                    │           system (status, settings)   RAM buffer ─► /dev/fb0
                    └─────────────────────────────────────────────────────────┘
```

- **No X11/Wayland/GPU.** The kernel only offers `simplefb` (`/dev/fb0`, 1200×1920,
  32-bit, mounted portrait). Slint's software renderer draws the UI **upright** into a
  RAM buffer; `src/platform/rotate.rs` turns only the changed rectangles into the panel's
  orientation (4×4 NEON blocks, 8 threads for big areas: ~7 ms for a whole frame) in a
  second RAM buffer, and those rectangles are copied to the framebuffer (reading from it
  is slow). Never let Slint rotate (`set_rendering_rotation`): it then reads every image
  down a column, a cache and TLB miss per pixel, which made the home page take 140–250 ms
  instead of 20. The whole frame is re-copied every few seconds at start-up and once a
  minute after, in case something else drew on it.
- **Nothing slow on the UI thread.** No sysfs/I2C reads, processes or network there: one
  blocking read stops every frame. Touch moves that pile up during a frame are merged
  (only the newest position goes to Slint).
- **Page switches crossfade**: `AppState.open(id)` calls `platform::request_transition()`;
  the platform keeps the old frame, renders the new page off screen, then blends the two
  straight into the framebuffer for 100 ms (4 threads, ~5 ms a frame). Change pages with
  `open(...)`, not by assigning `AppState.current`, or the switch won't animate.
- **Screen off/on fades too**: turning off fades the picture to black and only then
  switches the backlight off (`ScreenPower::backlight_off`); turning on lights the
  (black) panel and fades the picture in (220 ms).
- **Landscape**: shown turned 90° (`DECK_ROTATION=1`, same numbering as fbcon:
  0 portrait, 1 landscape Home-right, 2 upside down, 3 landscape Home-left). The UI is
  960×600 logical pixels at scale 2.
- **Auto-rotate (landscape only)**: `src/platform/accel.rs` reads the LIS2DS12 on a
  thread of its own while the screen is on (each axis read blocks ~400 ms: the driver
  powers the sensor up and waits for a sample); two agreeing readings past ±1100 counts
  flip between 1 (Home right) and 3 (Home left) with a crossfade. Only the turn into the
  panel changes, nothing is re-rendered. Portrait is never
  entered. `DECK_AUTOROTATE=0` pins `DECK_ROTATION`. The current rotation is written to
  `/tmp/assistant-rotation` so `assistant tap/screenshot` map coordinates correctly.
- **Touch**: read straight from evdev, first finger only, mapped through the rotation.
- **CPU speed**: `src/platform/cpu_speed.rs` asks the `e7870-cpufreq` kernel module
  (`deploy/exynos7870-cpufreq/`, see docs/kernel.md) for 1586 MHz while the screen is on
  and 546 MHz while it is off (the bootloader leaves 902 MHz). `DECK_CPU_ON` /
  `DECK_CPU_OFF` override (kHz, 0 = leave alone).
- **Console**: the app owns tty1 and switches it to graphics mode, so the text console
  can't draw over it.

### Source map

| Path | What |
|---|---|
| `src/main.rs` | Start-up, command line (`spotify-auth`, dev tools) |
| `src/platform/mod.rs` | Custom Slint platform: event loop, rotation, frame timing |
| `src/platform/rotate.rs` | Turns changed rectangles of the upright frame into the panel's orientation |
| `src/platform/cpu_speed.rs` | CPU speed by screen state (e7870-cpufreq module) |
| `src/platform/fb.rs` | Framebuffer mapping, pixel format, VT graphics mode |
| `src/platform/touch.rs` | evdev touchscreen |
| `src/platform/power.rs` | Backlight (background writer thread), idle timeout, power key |
| `src/settings.rs` | `~/.config/assistant/settings.json` |
| `src/modules/mod.rs` | Module list (home tiles) and wiring |
| `src/modules/system.rs` | Status bar, Settings page, power off/reboot |
| `src/modules/spotify/` | `api.rs` Web API client · `auth.rs` PKCE login · `mod.rs` worker + UI glue |
| `src/modules/fetch.rs` | Downloads and cached pictures for News and Space |
| `src/modules/news/` | `sources.rs` feeds and channels · `feed.rs` reads feeds and article pages · `rank.rs` groups and sorts stories · `data.rs` downloads · `mod.rs` layout, reading, On air |
| `src/modules/space/` | `sky.rs` orbits (SGP4), Sun, Moon, planets, passes · `scene.rs` draws the globe and sky on its own thread · `paint.rs` dots and lines · `data.rs` downloads · `mod.rs` UI glue |
| `src/modules/terminal/mod.rs` | pty + bash, `vt100` parser, glyph rendering, keys |
| `src/modules/smarthome/` | `tuya.rs` Tuya LAN protocol 3.5 · `iot.rs` discovery + one connection per switch · `power.rs` sleep and Wake-on-LAN · `mod.rs` lights and tailnet devices for the Deck · `bridge.rs` the same for Sloppy Web. No page of its own |
| `src/modules/deck/` | `step.rs` the steps and their keys · `run.rs` carries them out · `world.rs` live state · `link.rs` SSH connection to the PC · `mod.rs` pages, editor, timer |
| `src/modules/ask/` | `mod.rs` conversation, checks, proposals · `voice.rs` recording |
| `pc/sloppy_link.py` | The PC side: stats, sound, apps, Claude, Whisper |
| `src/modules/t3/mod.rs` | T3 Code remote: environment picker, polling, Markdown → text |
| `src/preview.rs` | Headless PC preview: renders the app to PNGs with scripted taps |
| `src/modules/stats/` | `sample.rs` /proc + /sys readers · `mod.rs` history, chart paths, UI glue |
| `src/devtools.rs` | `tap`, `swipe`, `screenshot`, `term-test` |
| `ui/app.slint` | Window, status bar, Home, Settings, power menu |
| `ui/spotify.slint` | Full-screen Spotify page, library grid, playlist view, device picker, home card |
| `ui/news.slint` | News page: cards, story, On air |
| `ui/space.slint` | Space page: tabs, side panels, launches |
| `ui/terminal.slint` | Terminal page + on-screen keyboard |
| `ui/stats.slint` | Stats page: section sidebar, chart card, stat grids, process list |
| `ui/theme.slint` | Colours, icons and the shared widgets (see "The look" in section 5) |
| `assets/space/` | Land dots and star catalogue for Space (sources and licence in its README) |
| `assets/fonts/` | Noto Sans (+ Arabic) for the UI, DejaVu Sans Mono for labels, read-outs and the terminal (the tablet has no fonts installed) |

### Spotify module details
- **Web API** (`api.spotify.com`), Premium required. Login is OAuth **PKCE** (no client
  secret). Client ID `e1527a00…` (your Spotify developer app, redirect
  `http://127.0.0.1:8888/callback`).
- Login file: `~/.config/assistant/spotify.json` (`client_id`, `refresh_token`, mode
  600). The refresh token rotates and is saved back automatically; if a refresh fails it
  re-reads the file once.
- A worker thread polls the player every **1.5 s** while the screen is on, nothing while
  it's off. Commands are sent immediately (~0.3–0.9 s each).
- Taps change the UI **instantly** and hold that value for **2.5 s**, because Spotify
  reports the old state for a moment; a failed command releases the hold.
- Artwork is downloaded and pre-scaled to the exact on-screen pixel size (cover 472 px,
  tiles 266 px), so the renderer never scales while scrolling.
- Long playlists: only ~32 rows exist at a time (windowed list); up to 1,000 songs loaded.
- **Sorting**: songs are sorted by the date they were added (newest first). Playlists
  are read from their **last page backwards**, so the newest songs appear first while
  older ones load. Liked Songs already come newest first. Playing a song sends the
  shown order (up to 100 songs from that point) to Spotify.
- **Backdrop**: when the song changes, the worker downloads the cover once and makes the
  sharp cover (524 px), a blurred, saturated, bottom-darkened backdrop for the player side
  (237×300 px, stretched; fading into the page colour on the right), and the page/panel/
  accent colours. ~1 s in the background. The library panel is a solid colour on purpose:
  in this software renderer a large image on screen slows every frame, even frames that
  don't redraw it, and a translucent panel over an image is costly to redraw while scrolling.
- Last used device: `~/.config/assistant/spotify-last-device`.

### Terminal module details
- `openpty` + `bash -l` in a new session with the pty as controlling terminal, `TERM=xterm-256color`.
- Output is parsed by the `vt100` crate and drawn with `fontdue` at 26 px (13 logical).
- Redraws are coalesced to one per frame and skipped when nothing changed, the screen is
  off, or the Terminal page isn't open.

---

## 3. Files on the tablet

| Path | |
|---|---|
| `/usr/local/bin/assistant` | The program |
| `/etc/systemd/system/assistant.service` | Starts it at boot as `theta` on tty1; stops the console services first |
| `/etc/udev/rules.d/90-assistant-backlight.rules` | Backlight writable by group `video` |
| `/etc/sudoers.d/assistant` | Allows the app's power actions and Wi-Fi helper to run without sudo prompts |
| `/usr/local/libexec/assistant-wifi` | Runs NetworkManager scans and joins on `wlan0` |
| `~/.config/assistant/settings.json` | Brightness, timeout |
| `~/.config/assistant/spotify.json` | Spotify login |
| `~/.config/assistant/spotify-last-device` | Device to wake |
| `~/.config/assistant/deck.json` | Deck pages and buttons |
| `~/.config/assistant/link.json` | Which PC the Deck and Ask Sloppy use |
| `~/.config/assistant/smarthome.json` | Switch ids and local keys (from `scripts/tuya-keys.py`) |

Logs: `journalctl -u assistant -f` (Spotify commands with timings, state changes,
screen on/off, frames slower than 80 ms).

Environment variables (in the service): `DECK_ROTATION`, `DECK_AUTOROTATE`, `DECK_FB` (default `/dev/fb0`),
`DECK_TOUCH` (auto-detected), `DECK_PERF=1` (frame statistics every 2 s).

---

## 4. Building and deploying (on the PC)

Tools (installed in your home folder): Rust (`~/.cargo`), zig 0.17.1 (`~/.local/opt`),
`cargo-zigbuild`. The arm64 fontconfig libraries for linking are in
`~/.local/share/spotify-deck-sysroot` (`scripts/make-sysroot.sh` recreates them).

```sh
scripts/build-tablet.sh   # cross-compile → target/aarch64-unknown-linux-gnu/release/assistant
scripts/deploy.sh         # build + copy + install service/rules + restart (asks for sudo password)
```

The binary targets glibc 2.41 (Debian 13).

Spotify login (only if you ever need to log in again), on the PC:

```sh
PKG_CONFIG_PATH=~/.local/share/spotify-deck-host/pkgconfig cargo build --release
./target/release/assistant spotify-auth e1527a00005f4e4bbf3f2adc21c3a770 deck-config.json
scripts/deploy.sh          # installs deck-config.json as the tablet's spotify.json
```

### Testing without touching the tablet

```sh
ssh tablet assistant tap 120 360             # tap at UI coordinates (960×600)
ssh tablet assistant swipe 700 520 700 200   # drag
ssh tablet assistant screenshot /tmp/s.png   # upright PNG (half size)
```

Taps are written into the touchscreen's input device, so they take the same path as a finger.

---

## 5. Adding a module

1. **`ui/<name>.slint`**: `export global <Name>State { … }` (properties + callbacks) and
   `export component <Name>Page inherits Rectangle { … }`.
2. **`ui/app.slint`**: import it, add the global to the `export { … }` line, and add
   `if AppState.current == "<id>": <Name>Page { }` in `AppWindow`.
3. **`src/modules/<name>/mod.rs`**: `pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>)`
   that connects the global's callbacks to real work. Do slow work in a thread and send
   results back with `ui.upgrade_in_event_loop(...)`. Use `screen.on_change(|on| …)` to
   pause while the screen is off.
4. **`src/modules/mod.rs`**: add an entry to `MODULES` (id, name, 24×24 SVG icon path,
   colour) and call your `init`. The colour tints the home tile and its icon, so pick a
   bright one.

### The look

Dark and technical: near-black blue-grey surfaces, 1 px hairline edges instead of
shadows, one cyan accent, monospace caps for labels and numbers. Use the tokens and
widgets in `ui/theme.slint` instead of hard-coded colours:

- `Theme.bg` / `panel` / `surface` / `surface-hi` (darkest first), `line` / `line-hi`
  (hairlines), `text` / `muted` / `dim`, `accent` (+ `accent-ink` for text on it), and
  state colours `ok`, `warn`, `danger`; `Theme.mono` is the monospace family.
- `Panel` (card), `SectionHeader` (accent tick, caps label, hairline, optional note),
  `Caption` (small mono caps), `Led` (status light), `Toggle`, `Tag`, `Toast`,
  `Button`, `IconButton`, `Bar`.
- No `drop-shadow`: on the tablet it is redrawn on every frame. For a glow, stack
  translucent shapes.
- Spotify keeps Spotify green (`Theme.spotify`) for its own "active" states.

---

## 6. Performance (measured on the tablet)

2026-11-29, CPU at 1586 MHz (`DECK_PERF=1` logs these every 2 s, including how long the
event loop was busy: idle should be ~2%):

| Action | Frame time |
|---|---|
| Scrolling a playlist's songs | ~21 ms (render 15, ~860 kpx) |
| Opening the home page | ~45–60 ms (was 217 ms with Slint rotating the wallpaper) |
| Opening other pages | ~15–45 ms, then a 100 ms crossfade at ~5 ms/frame |
| Turning the whole frame into the panel (rotate.rs) | ~7 ms |
| Brightness slider | 1.5–2 ms per frame (backlight write is on a background thread) |
| Terminal output | only redrawn when visible and changed |
| Loading a playlist's songs | ~1.5 s (Spotify API) |

---

## 7. Getting the old console back

```sh
sudo systemctl stop assistant
sudo systemctl start getty@tty1 gtaxllte-console-keyboard gtaxllte-touchscroll gtaxllte-powerkey gtaxllte-status
```

To make that permanent, run `sudo systemctl disable assistant` and `sudo systemctl enable`
the same `gtaxllte-*` services. They are disabled because the app replaces them.

## 8. Known limitations
- Spotify control needs Premium and an active Spotify device somewhere.
- Terminal: one finger only, no copy/paste, no physical keyboard support yet.
- Arabic song titles use Noto Sans Arabic; mixed-direction text may not be perfect.

### Computer sleep and wake

The **Sleep** and **Wake** steps of the Deck and Ask Sloppy. Sleep requests
Linux suspend using the tablet's existing SSH key. Wake sends a standard magic
packet; the button's online state updates from Tailscale when the computer reconnects.
A sent packet is not proof that the computer woke up. Offline can also mean
unreachable, rather than asleep.

Copy `deploy/tailscale-power.example.json` to
`~/.config/assistant/tailscale-power.json` on the tablet and set the Tailscale
peer name, SSH destination, Ethernet MAC, and LAN broadcast IPv4 address for
each computer. SSH must already work noninteractively with a trusted host key.
The configuration is read again while the Deck is open.

The `t3-pc` alias (T3 bridge, Spotify launch, sleep) uses **port 2222**. The PC runs
Tailscale SSH, which takes port 22 on its tailnet address. The tailnet's `check` rule
then holds every connection until a browser approval, which expires every 12 h.
OpenSSH also listens on 2222 (`deploy/50-assistant-tablet-ssh.conf` in
`/etc/ssh/sshd_config.d/`), and Tailscale leaves that port alone. On the PC, the
tablet's key in `~/.ssh/authorized_keys` is `restrict,from="<tablet tailnet IPv4>"`.
It can run any command but gets no PTY or forwarding, and it works only from the
tablet. The tablet's `~/.ssh/config` entry has `Port 2222`, and its `known_hosts` has
the PC's OpenSSH host key for `[<PC tailnet IPv4>]:2222`.

On that Linux PC, `deploy/49-assistant-suspend.rules` can be installed into
`/etc/polkit-1/rules.d/` by an administrator. It permits the `theta` account to
suspend, including when multiple sessions are present, but does not bypass sleep
inhibitors. Adapt the username for another computer.

Wake-on-LAN must be enabled in firmware and the network adapter. The tablet must
be on the computer's LAN; Tailscale itself cannot deliver packets to a sleeping
peer. Remote wake from a different network would need an always-on LAN relay.
The app never sleeps the PC automatically.
