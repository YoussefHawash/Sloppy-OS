<img src="assets/icon.svg" width="64" height="64" alt="">

# Sloppy OS

Sloppy OS runs Debian 13 on a Samsung Galaxy Tab A 10.1 (SM-T585) with a custom
Linux 6.18.65 kernel and a framebuffer assistant shell. The shell starts at
boot and hosts these modules:

| Module | What it does |
|---|---|
| **Deck** | Sloppy Deck: pages of customizable buttons for lights (Tuya, direct on the LAN), music, the PC, tailnet devices (sleep, wake, SSH), timers and multi-step routines, with live state. |
| **Ask Sloppy** | An assistant you type or talk to. It controls the same things as the Deck and can build Deck buttons for you. |
| **Spotify** | Spotify Connect controls, playlists, lyrics, and [SSH app launch](docs/assistant-app.md#open-spotify-on-another-device) from the device picker. |
| **News** | A small news station: US politics, tech, space and the world from about 35 outlets, sorted by how many of them report a story. Stories open as text; live channels play on the PC; **On air** rotates the headlines by itself. |
| **Space** | Live satellites on a globe with their next passes, the night sky from where you are, and upcoming rocket launches. |
| **Terminal** | A real login shell (`bash -l` on a pty) with its own on-screen keyboard. Replaces the console. |
| **Settings** | Brightness, screen-off timeout, Wi-Fi/battery status, restart, power off. |

At startup, the tablet types out **Sloppy OS** with a blinking cursor, then fades into
the assistant home screen with a clock, a now-playing card and the module tiles.

## Documentation

- [docs/assistant-app.md](docs/assistant-app.md): the app, its modules, files, building, adding modules
- [docs/kernel.md](docs/kernel.md): every kernel, device-tree and system change on the tablet
- [web/README.md](web/README.md): Sloppy Web, a personal web app the tablet serves on the tailnet
- [kernel/README.md](kernel/README.md): kernel patches, device tree, initramfs startup script, and build instructions

## How it works

- One Rust binary (`assistant`), UI in [Slint](https://slint.dev) (`ui/*.slint`).
- No X11/Wayland/GPU: Slint's software renderer draws into a RAM buffer that is copied
  to `/dev/fb0`; touch is read from evdev (`src/platform/`).
- Landscape by default (`DECK_ROTATION=1`, fbcon numbering).
- Screen power is handled by the app: idle timeout, wake with Home or the power key
  (short press = screen on/off, long press = power menu). While the screen is off the
  app draws nothing and stops polling Spotify. The backlight is the biggest drain (~430 mA).

## Adding a module

1. `ui/<name>.slint`: an `export global <Name>State { … }` (state + callbacks) and an
   `export component <Name>Page`.
2. `ui/app.slint`: import it, re-export the global, add
   `if AppState.current == "<id>": <Name>Page { }`.
3. `src/modules/<name>/`: an `init(ui, screen)` that wires the global to real work;
   register it in `src/modules/mod.rs` (`MODULES` + `init`).

## Build and deploy

```sh
scripts/make-sysroot.sh     # once: arm64 fontconfig libs for linking
scripts/deploy.sh           # cross-build (cargo-zigbuild) + install + restart on `ssh tablet`
```

Spotify login (once, on a PC with a browser; needs a Spotify app with redirect URI
`http://127.0.0.1:8888/callback`):

```sh
cargo build --release && ./target/release/assistant spotify-auth <client-id> deck-config.json
scripts/deploy.sh           # installs deck-config.json as ~/.config/assistant/spotify.json
```

## Testing on the device

```sh
ssh tablet assistant tap 120 360            # tap at UI coordinates (960x600)
ssh tablet assistant swipe 700 520 700 200  # drag
ssh tablet assistant screenshot /tmp/s.png  # upright screenshot
ssh tablet journalctl -u assistant -f       # logs (Spotify commands with timings)
```

## Getting the old console back

```sh
sudo systemctl stop assistant
sudo systemctl start getty@tty1 gtaxllte-console-keyboard gtaxllte-touchscroll gtaxllte-powerkey gtaxllte-status
```
