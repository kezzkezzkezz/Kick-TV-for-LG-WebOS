# Kick TV for webOS

A TV-friendly, remote-control-first Kick client for **rooted LG webOS 5.x** TVs.
The current app is the pure Rust native app **Kick** (`com.tvcontrol.nativeplayer`) in [`native/`](native/README.md).
It replaces the old web app (`com.tvcontrol.kick`).
The sections below about the web app describe that legacy client, kept for reference.
The TV's web app runtime is Chromium 68, so all frontend code is plain **ES5** (no arrow functions,
`let`/`const`, template literals, `fetch`, etc.).

It provides browse/search/categories, followed channels, HLS live playback (hls.js), live chat with
7TV emotes, and a phone/PC "companion" page served on port `8787` for signing in with Kick
(OAuth 2.1 PKCE), entering Kick app keys and syncing followed channels from a kick.com session token.

## Components

| Folder | What it is |
| --- | --- |
| `native/` | The current native Rust Kick app (`com.tvcontrol.nativeplayer`), titled **Kick**. |
| `app/` | Legacy: the old webOS web app (HTML/CSS/ES5 JS, vendored hls.js and qrcode.js). |
| `service/` | Legacy: the original Node.js webOS JS service (runs on the TV's built-in Node 8.12). Still packaged in the `.ipk` and kept as the Luna fallback. |
| `daemon/` | `kick-daemon`: a static ARMv7 Rust replacement for the Node service (same HTTP API on `8787`, plus `/rpc/*` and SSE `/events`). TV install/boot/check scripts are in `daemon/tv/`. |
| `extension/` | "Kick TV Token Sync" Chrome/Edge MV3 extension that sends the kick.com `session_token` to the TV. |
| `scripts/` | `pack_ipk.py` (builds the `.ipk`), `deploy.ps1` (build + install on the TV from Windows), `install.sh` (run on the TV), `tools/` (helper scripts). |

## Prerequisites

- A rooted LG webOS TV with the **Homebrew Channel** installed (needed for dev-mode `.ipk` installs
  and for boot scripts in `/var/lib/webosbrew/init.d`).
- A way to run commands on the TV as root from the PC (the deploy scripts call helper scripts
  `tvsh.py` / `lgtv.py` from their parent folder; those helpers are not part of this repo).
- Python 3 (packaging, local HTTP server used during deploy).
- For the daemon: Rust + [`cargo-zigbuild`](https://github.com/rust-cross/cargo-zigbuild) and Zig.

## Build

Build the current native app with `bash scripts/build.sh` inside `native/` (see [`native/README.md`](native/README.md)).

Legacy: package the old web app + Node service (only for rollback):

```sh
python3 scripts/pack_ipk.py      # writes scripts/com.tvcontrol.kick_<version>_all.ipk (+ .sha256)
```

Cross-compile the Rust daemon for the TV (32-bit ARMv7, static musl):

```sh
cd daemon
cargo test                                                   # host unit tests
cargo zigbuild --release --target armv7-unknown-linux-musleabihf
# -> target/armv7-unknown-linux-musleabihf/release/kick-daemon
```

## Deploy

- **App + service:** from Windows, `powershell -ExecutionPolicy Bypass -File scripts\deploy.ps1`.
  It packs the `.ipk`, serves `scripts/` over HTTP from the PC, has the TV download and install it
  (`scripts/install.sh`), then launches the app.
- **Daemon:** `daemon/tv/deploy-daemon.ps1` copies the binary, the boot script
  `70-tvcontrol-kick-daemon` and `install-daemon.sh` to the TV; the boot script starts the daemon on
  `0.0.0.0:8787` with data in `/media/developer/tvcontrol-kick-data.json`.
  Rollback to the Node service: `deploy-daemon.ps1 -Rollback` (creates
  `/media/developer/kick-daemon.disabled`); `-Enable` undoes it.
- `daemon/tv/tvcheck-phase*.sh` are on-TV test scripts that use test port `18787` and `/tmp` data only.

### Hard-coded addresses and paths (edit for your setup)

- `scripts/deploy.ps1` and `daemon/tv/deploy-daemon.ps1` hard-code the **PC's LAN IP** (the address the
  TV downloads from) and assume the layout `<lgtv folder>\kick-app\` / `<lgtv folder>\kick-daemon\`,
  with `tvsh.py` / `lgtv.py` in the parent folder. In this repo they sit in `scripts/` and
  `daemon/tv/`, so adjust those paths (or the helper locations) before running.
- `scripts/pack_ipk.py` was adjusted to read `app/` and `service/` from the repository root and still
  writes the `.ipk` next to itself in `scripts/`.
- The TV's LAN IP (`<TV_IP>`) is hard-coded as a fallback/default in `app/app.js`,
  `service/service.js`, `daemon/src/config.rs`, `daemon/tv/install-daemon.sh`,
  `extension/background.js` and `extension/popup.html`, and appears in daemon tests.
- Comments in the deploy scripts mention a local Windows user folder path.

## Token-sync extension

Load `extension/` unpacked in Chrome/Edge (`chrome://extensions` -> Developer mode -> Load unpacked).
It reads the kick.com `session_token` cookie and POSTs it to `http://<TV_IP>:8787/api/session`,
on cookie changes, browser start and every 15 minutes. Set the TV companion URL in the popup.
The token is never displayed; only a SHA-256 hash of the last synced token is stored.

## Secrets and configuration

No Kick credentials are stored in this repository. The Kick **Client ID / Client Secret** and the
kick.com **session token** are entered on the companion page (or synced by the extension) and saved
only on the TV in its data file (`tvcontrol-kick-data.json`), which is git-ignored.

## Missing assets

`app/appinfo.json` references `icon.png` / `largeIcon.png` and `app/index.html` references
`logo.png`; these image files were not present in the source folder and are not included here.

## Status

- Rust daemon Phase 0 (toolchain, TLS/Cloudflare and boot checks): done.
- Phase 1 (core server, atomic storage, companion, CORS): done.
- Phase 2 (Kick API client, OAuth 2.1 PKCE, follow sync, chat send, thumbnail cache): done.
- **Current state (30 Dec 2026):** the native Kick app (`com.tvcontrol.nativeplayer`, 0.7.1 onward) is the Kick app.
  The custom home screen's Kick tile opens it; the migration patch is `scripts/tools/patch_home_native_kick.patch`.
  `kick-daemon` and token sync are unchanged.
- **Historical: Phase 3 (switchover) is in progress / paused.** `app/app.js` already contains the Phase 3
  transport change: it calls `kick-daemon` at `http://127.0.0.1:8787` (`POST /rpc/<method>`,
  `EventSource /events`) and falls back to the Luna Node service when the daemon is unreachable or
  refuses the `file://` request, or when `localStorage["tvc.kick.transport"]` is `"luna"`.
  The on-TV verification of this switchover was paused before it finished, so treat it as
  **work in progress / unverified**.

## License and attribution

See [`LICENSE-kick-tv.txt`](LICENSE-kick-tv.txt): this app is forked from
`barisahmet/kick-tv-webos` (MIT License, Copyright (c) Ahmet Baris).

Vendored third-party files in `app/`:

- `hls.min.js` - hls.js 1.7.3, Apache License 2.0 (unchanged from upstream).
- `qrcode.js` - QR Code generator by Kazuhiko Arase, MIT License (unchanged from upstream).

This project is released under the [MIT License](LICENSE), which keeps the original copyright notice
from `barisahmet/kick-tv-webos` alongside the copyright for this fork's changes.
