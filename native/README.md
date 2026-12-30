Since 0.7.1 this is the main **Kick** app on the TV (`com.tvcontrol.nativeplayer`), using the Kick icon. It replaces the old web app.
The build copies `player/webos/icon.png` and `player/webos/largeIcon.png` into the package; PNGs are git-ignored, so place the 80x80 and 130x130 Kick icons there before building.

# Kick TV native app (milestone N5: account, sign-in QR and chat send, on N2 real data and the N3 player, v0.6.0)

The native Rust Kick app for rooted LG webOS 5 TVs. It has no JS, Python or Node. Version 0.4.0 adds the app shell and UI kit (N1) on top of the N3 player, plus player hardening:

- **UI (`ui/`, crate `kick-ui`):** the screens are drawn in software into one 1920x1080 ARGB canvas.
  - The TV uploads the canvas to an SDL streaming texture with blending off, so transparent pixels show the video plane.
  - The same pixels can be written to PNG on any machine (`uishot`), so the screenshots match the TV exactly.
  - Text uses ab_glyph (outlines are read per glyph) with the TV's own LG Smart UI fonts and DroidSansFallback for CJK. They are read at run time from `/usr/share/fonts` (or `KICK_FONTS`) and never packed or committed. Emoji are dropped because the TV has no colour emoji font.
- **Screens (fake data until N2):** a sidebar with Following, Browse, Categories and Search, plus a Channel page, the player overlay and an exit dialog.
  - **Following:** live and offline sections.
  - **Browse:** category chips and a 4-column grid.
  - **Categories:** a 6-column grid of tiles.
  - **Search:** an on-screen keyboard plus results. Digits come from the number keys; RED deletes.
  - **Channel page:** Watch, and Follow/Unfollow with a toast.
  - **Player overlay:** OSD, stats (OK), loading, error.
  - **Focus engine:** section-aware rows (`focus.rs`).
  - **Back:** content goes to the sidebar, then the sidebar goes to Following, then Following opens the exit dialog. EXIT exits.
- **Deep link:** `{"slug":"<channel>"}` in the launch params opens the player straight away, as in N3.
- **Faster start:** the decoder (`NDL_DirectMediaInit`/`Load`, about 1.8 s on the TV) now loads on its own thread at session start, in parallel with the daemon lookup, the playlists and the first segment.
  - The load is guessed as the variant size and the last audio rate (`/tmp/kickplayer.rate`, default 48 kHz). If the guess is wrong, the decoder reloads.
  - For deep links the network starts before SDL init.
  - `start_back` is now 2 segments (was 3).
  - `--preload 0` restores the old order, for A/B timing.
- **Resolution / rate change:** the demuxer reads the SPS on every keyframe (`h264.rs`). When the picture size or the PCM rate changes, the pacer asks the sink to reload the decoder, then re-anchors the timeline on that keyframe (`Stats.reloads`).
- **Suspend / resume:** SDL app events (0x103-0x106) and window HIDDEN/MINIMIZED/SHOWN/RESTORED map to suspend/resume (`life.rs`). FOCUS_LOST alone is ignored.
  - Suspend stops the session and unloads NDL.
  - Resume restarts the same channel at the live edge if the player is still open.
  - All window/app events are logged raw, so the offsets can be checked on the TV.
- **Sessions (`session.rs`):** each play is a session: sink preload, then the network, then the pacer. Stopping it (Back, suspend, a new channel) joins it and unloads the decoder.

## N5: Account, sign-in QR and chat send (v0.6.0)

- **Account** is the fifth sidebar item. It shows three status rows from getState (Kick app keys saved, Kick sign-in, session token for follows) and a QR code for the daemon's phone page (`url` from getState, for example http://10.1.1.252:8787). That page is where the Kick Client ID/Secret and "Sign in with Kick" already live, so the daemon needed no change. The screen updates by itself over /events when the phone finishes; OK asks again. `qr.rs` wraps the pure-Rust `qrcodegen` crate (integer module size, quiet zone 4). The decoded QR in the box screenshots matches the address.
- **Chat send:** while watching, YELLOW opens a keyboard over the lower left (letters, digits, `. , ! ? ' - : @ # /`, Shift, Space, Del, Send; the remote's digit keys and desktop letters also type; RED deletes, GREEN sends, BLUE clears, Back closes). It calls `/rpc/sendChat`. A refusal keeps the draft and shows the reason under the input; success closes it with a toast (the message comes back through the chat socket like everyone else's). Signed out, YELLOW shows a toast that points at Account.
- **Loop timings (for the TV):** every pass of poll+handle, apply, render, texture upload, present and the 16 ms delay is timed; a pass over 300 ms logs `SLOW <phase>: N ms` and the exit summary lists the slowest pass per phase. Reason: Kierran's session on the TV logged one Down key that took 38 s to reach the screen (render itself 40 ms) and nothing said where the time went.
- **Box test:** `kickplayer --shots DIR --daemon HOST:PORT --scene n5` against a signed-out daemon and one whose data file holds a fake OAuth block (the send path stops at "Nothing is playing on the TV", so nothing reaches Kick).

## 0.7.0: channel profiles with past streams

Selecting a channel anywhere (Following, Browse, Categories, Search) opens its profile: avatar, name, live/offline status, viewers and title when live, a Watch live button (focused by default when live, hidden when offline), Follow, and a Past streams row (thumbnail, title, date, duration, views). Down moves to the past streams, Left/Right moves along them.

Past streams list: kick-daemon /rpc/fetch with /api/v2/channels/<slug>/videos (that list no longer fills `source`), plus web.kick.com/api/v1/channels/<channelId>/videos fetched directly for the signed per-video thumbnails. Playing one looks up web.kick.com/api/v1/channels/<channelId>/videos/<uuid> for `recording_url` and plays the HLS master through the same pipeline. The VOD playlist is complete (ENDLIST), so it is loaded once and read from the start, not the live edge. No chat. OK or the play/pause media key pauses and resumes; Left/Right seek 10 s, holding Left/Right for 0.6 s seeks 60 s and keeps going every 0.5 s; the rewind/fast-forward media keys seek 10 s. A seek reloads the decoder at the segment containing the target (about 10 s segments). The OSD shows a progress bar with elapsed / total. Back returns to the profile with the same past stream focused; Back again returns to where the profile was opened, with focus kept. No daemon change.

## Installing on the TV: use a plain path

luna://com.webos.appInstallService/dev/install with "ipkUrl":"/tmp/np060.ipk" installed 0.6.0. The same file given as file:///tmp/np060.ipk or served over http:// failed with errorCode -5, ipk verified failed. The 0.5.0 IPK that had installed earlier failed the same way through file://, so the package itself was not the cause. The "downgrade": true field in the status messages also appears on installs that succeed. scripts/ontv.sh install now refuses a file:// URL.

## 0.5.1: Browse scrolls as one page

Kierran's report from the TV: on Browse the category chips stayed put and the tiles scrolled over them (chip text showed through the gaps between tile columns). Now the title, the chip row and the tiles scroll up and out together, the same way the web app's Browse works (its chips sit inside the scroller). Following's title scrolls with its content too. \`ui/tests/walk.rs\` (\`browse_chips_scroll_away_with_the_tiles\`) fails on 0.5.0's render and passes now; \`uishot\` has two scrolled-Browse scenes (17, 18).

## N2: real data from kick-daemon (v0.5.0)

The fake data is gone: every screen is filled from kick-daemon on `127.0.0.1:8787` (`--daemon` / `tune` to change).

- **Data flow:** `kick-ui` stays pure. `App` queues `net::Req` in `app.out` and takes `net::Res` through `app.apply()`; `player/src/backend.rs` runs the I/O on worker threads (3 for RPC, 2 for images, 1 for `/events`, 1 for chat) and answers on one channel the UI loop drains every frame.
- **Following:** `getState` gives the followed list (and the signed-in user), then live status per channel: one `channelBatch` call on a daemon that has it, else `/rpc/channel` per slug, 4 at a time (the TV's current daemon). Live first (pinned, then viewers), then offline (pinned, then name), refreshed every 60 s like the web app. Channels Kick no longer has show "Channel not found".
- **Browse / Categories / Search:** `browse` per category chip (a category opened from Categories that is not a top chip is added as a chip), `categories`, and Kick `search` 450 ms after typing pauses (local matches show meanwhile; stale replies are dropped).
- **Channel page:** fresh `channel` reply (followers, uptime from `startedAt`, avatar, thumbnail). Follow/Unfollow calls `/rpc/follow` (optimistic, undone with a toast if the daemon refuses).
- **Live updates:** `/events` SSE. `state` events refetch `getState` (so follows made in the web app show up); reconnects with 1-15 s back-off.
- **Daemon down:** cached data stays on screen with a banner ("Kick service on the TV isn't answering… retrying"); when `/events` connects again everything is refetched.
- **Images (`ui/src/images.rs`):** thumbnails, avatars, emotes, Twemoji and badges are fetched off the UI thread (kick.com and 7TV through the daemon's `/img` proxy, which also caches them for the web app; jsdelivr directly), decoded (JPEG with DCT downscale, PNG, WebP; pure Rust) and scaled to the size they are drawn at, then kept in a 24 MB / 400-entry LRU. Failed images retry after 60 s. 720p browse thumbnails are requested at 360p.
- **Chat in the player overlay (`player/src/chat_ws.rs`, `ui/src/chat.rs`):** same path as the web app: `chatConnection` for the Pusher key and cluster, a rustls websocket subscribed to `chatrooms.<id>.v2` and `chatrooms.<id>`, ping/pong, dedupe by id, 70 lines. Kick `[emote:ID:name]` and 7TV emotes are images; emoji are **Twemoji PNGs** (jdecked/twemoji 15.1.0, same ids as the web app's commit 31f00ee: FE0F dropped unless there is a ZWJ), never tofu. Badges are role + image badges merged and sorted by `sort_order` (kick.com order), custom subscriber badges by months from `/api/v2/channels/<slug>`, and the web app's role icons drawn procedurally. Right/Left/GREEN toggles chat; redraws for chat are capped at 4 per second.
- **Text:** characters no font covers are left out instead of drawn as boxes.
- **Daemon:** one new RPC, `channelBatch {slugs: [...]}` -> `{channels: [<same object as /rpc/channel>, ...]}` (max 60, 5 Kick lookups at a time, `{slug, error}` for a failed one). Nothing else changed, so the web app is unaffected; the native app falls back when the method is missing (404).

Screenshots against a real daemon on the box: `kickplayer --shots <dir> [--daemon host:port] [--video-bg frame.jpg] [--scene down]` runs the real App, backend, image cache and chat (no SDL, no video) and writes PNGs.

## Layout

| Path | What |
|---|---|
| `Cargo.toml` | workspace (`player`, `ui`, `ipkpack`), release profile |
| `ui/` | `kick-ui`: `canvas.rs` (ARGB canvas, rounded rects, gradients, alpha masks, image blits, polygons), `text.rs` (ab_glyph glyph cache, fallback, ellipsis, wrap), `theme.rs`, `data.rs` (models, daemon JSON parsing, fake data for tests), `net.rs` (Req/Res), `images.rs` (decode, scale, LRU), `chat.rs` + `emoji.rs` (chat lines, badges, Twemoji), `shot.rs`, `focus.rs`, `app.rs` (state, keys, Back/Exit), `render.rs` (all screens), `bin/uishot.rs` (PNG screenshots and `--bench`) |
| `player/` | the `kickplayer` crate: `daemon.rs` (HTTP/1.1 RPC + SSE client), `backend.rs` (workers, image fetch, `/events`, chat control), `chat_ws.rs` (Pusher socket), `shots.rs` (headless screenshots), `hls.rs`, `ts.rs`, `h264.rs` (SPS size), `aac.rs`, `player.rs` (pipeline, pacer, `Sink::ensure`), `session.rs`, `life.rs`, `tv.rs` (SDL texture shell, keys, lifecycle, async NDL sink), `main.rs` (config, metrics, headless) |
| `player/webos/appinfo.json` | test app id `com.tvcontrol.nativeplayer` (`type: native`) |
| `ipkpack/` | small Rust IPK packer |
| `scripts/build.sh` | builds the TV binary and the IPK |
| `scripts/livesim.py`, `scripts/livesim-gen.sh` | local "live" HLS simulator (1080p then 720p, ffmpeg test pattern) for headless tests without tokens |

Not in git: `sysroot/` (the TV's `libSDL2`, `libSDL2_ttf` and `libNDL_directmedia` for linking), `testdata/seg.ts` (tests skip without it), the TV fonts, icons, screenshots and any build output.

## Build and test

    rustup target add armv7-unknown-linux-gnueabi
    ./scripts/build.sh                                   # -> pkg/com.tvcontrol.nativeplayer_<ver>_arm.ipk
    cargo test --workspace --no-default-features         # 65 tests: canvas, text, focus, app + data flow, data parsing, images, chat, emoji, daemon client, h264, life, pacer, demux, aac, hls
    (cd ../daemon && cargo test)                         # 43 daemon tests, incl. channelBatch
    KICK_FONTS=/path/to/lg-fonts cargo run --release -p kick-ui --features shot --bin uishot -- shots/ --video-bg frame.jpg
    KICK_FONTS=/path/to/lg-fonts cargo run --release -p kick-ui --features shot --bin uishot -- --bench 20

Headless start-up check against the simulator (no TV, no tokens):

    scripts/livesim-gen.sh /tmp/livesim && DELAY=0.6 python3 scripts/livesim.py 8899 /tmp/livesim &
    echo http://127.0.0.1:8899/master.m3u8 > /tmp/url.txt
    cargo run --release --no-default-features -p kickplayer -- --headless --url-file /tmp/url.txt --runsecs 36 [--preload 0]

## N1 results on the box (14 Dec 2026)

- **Tests:** 31 unit tests pass: 15 in `kick-ui` and 16 in `kickplayer`. The player tests include a mock-sink test: 1080p then a 720p keyframe gives exactly one reload, and pts restart at 0 on the new keyframe. There is also a failed-load test.
- **Headless, simulator, 0.6 s per request:**
  - With preload: first keyframe fed at **+1.81 s** after session start.
  - With `--preload 0` (the N3 order): **+3.61 s**.
  - A 1080p to 720p switch at 18 s: detected from the SPS, reloaded (simulated 1.8 s), re-anchored, no stalls, A/V -10 ms.
- **UI render (x86 box):**
  - 2-8 ms per full frame warm.
  - Exit dialog (full-screen scrim): 16 ms.
  - First frame with a cold glyph cache: 330 ms, plus 270 ms font load.
  - TV numbers are in the test plan.
- **TV build:** compiles for `armv7-unknown-linux-gnueabi.2.28` (2.3 MB stripped). Not run on the TV in this milestone.

## On-TV step 1 results (14 Dec 2026, TV under load, nothing on screen changed)

The ARM `uishot` ran from `/tmp` over the root shell while the TV was playing Kick in the web app (load average about 38, WebAppMgr at about 180% CPU):

- **PNG renders:** 8 of 16 screens rendered on the TV are pixel-identical to the box renders (with the first fontdue build).
- **fontdue was too slow on the TV:** it parses every glyph when a font loads. Loading the 3 LG faces took **16.5 s**, and warm frames took 80 to 370 ms (exit dialog 322 ms). That failed the targets.
- **Fix in 0.4.1, ab_glyph:** it reads outlines per glyph, so font load is **45 ms**. Together with an integer alpha-blend, warm frames are now 9 to 60 ms (Browse 55 ms, OSD 60 ms, exit dialog 85 ms), so the targets (warm under 60 ms, dialog under 150 ms) are met under that load. Glyph shapes differ from fontdue by at most 1 intensity step on a handful of pixels.

## On-TV bursts (`scripts/ontv.sh`)

`scripts/ontv.sh` runs the plan below as short bursts. Each burst records the foreground app and the channel being watched (the daemon's `playing.slug`), arms a watchdog that restores the TV even if the shell dies, runs one test with a `runsecs` safety net, then relaunches Kick, `com.tvcontrol.nativeplayer`, with `{"slug": "<slug>"}` (or the previous app).

- **Launch params for tests:** `keys` (scripted remote keys, e.g. `wait1000,down,ok,back`, `play:<slug>`), `url_file` (HLS URL read from a file, for the simulator), `preload`, `runsecs`.
- **Subcommands:** `record`, `install <ipk-path>`, `nav`, `start <pairs>`, `fmt` (simulator: 1080p then 720p, rate-guess check), `susp` (Home while playing, then relaunch), `back`, `restore`, `remove`.
- **Simulator:** run `BIND=0.0.0.0 python3 scripts/livesim.py 8899 <dir>` on the PC (segments from `scripts/livesim-gen.sh`).
- **Log lines:** `key->present N ms` per scripted or real key, plus the raw SDL window and app events.

## On-TV test plan

Before starting:

- Record the foreground app and input: `luna-send -n 1 -f luna://com.webos.applicationManager/getForegroundAppInfo '{}'`.
- Note that `com.tvcontrol.nativeplayer` (Kick) is installed and `kick-daemon` is healthy.
- Install the 0.4.0 IPK with `dev/install` as in N3.

1. **UI bench, offscreen, no screen change.** Copy the ARM `uishot` to `/tmp`, then run `KICK_FONTS=/usr/share/fonts /tmp/uishot --bench 10` and `/tmp/uishot /tmp/shots`.
   - Want: warm frames under 60 ms, and the exit dialog under 150 ms. If slower, add dirty-rect updates.
   - Compare the PNGs with the box shots for font and fallback rendering.
2. **Cold launch to Following.** Launch without params. Check `first UI frame` and `fonts loaded` in `/tmp/kickplayer.log`, and the `ui frames … avg/max` line on exit.
   - Want: UI on screen within 1.5 s of launch, and key-to-redraw under 100 ms.
3. **Navigation.** Walk every screen. Then Back, Back, Back to the exit dialog, choose Cancel, then Exit.
   - Press the EXIT key and read its scancode/sym from the log. The mapping is a placeholder until it's confirmed.
4. **Start-up time, 5 launches per mode, live 1080p channel.**
   - Launch with `{"slug":"<live channel>"}`, then with `{"slug":"…","preload":0}`.
   - Read the SUMMARY marks: `process start`, `window ready`, `NDL preload start`, `NDL loaded`, `master playlist`, `first keyframe fed`, `NDL playing (first frame)`.
   - Want: preload at or under 3.0 s from process start to `NDL playing` (N3 was 5.7 s), and preload clearly faster than the A/B.
   - Check that NDL init/load on the loader thread followed by feeding from the session thread gives no NDL errors.
5. **Audio-rate guess.** Play a 44.1 kHz channel after a 48 kHz one. Expect one `preloaded … reloading` line, then a correct guess on the next launch.
6. **Resolution change.** Use a channel whose encoder restarts, or force variant changes with `height=720` and then `1080` in `tune`.
   - Want: a `format change` line, `decoder reloaded, timeline re-anchored`, picture and aspect right afterwards, A/V within ±60 ms, and `reloads` visible in the stats.
7. **Suspend and resume while playing.** Do each of these: Home button and back via the home bar, input switch and back, and screen off/on (Quick Start+ standby).
   - In the log, confirm which events arrive (`event type=0x… window_event=…`) and that byte 12 is the window event id. Expect `suspend: stopping … unloading`, then `resume: restarting …`.
   - Want: no audio while in the background, and video back within about 3 s of resume.
   - If webOS kills the app in the background instead, note it. The deep-link param brings it back.
8. **Back from the player.** Want: NDL unloaded within 1 s and the Channel page shown. Then play a second channel and check there is no leak (`VmRSS` in STAT).
9. **Soak, 3 h or more, on one live channel.** Watch STAT for stalls, `reloads`, A/V drift, RSS growth and CPU. Do one suspend/resume in the middle.

Afterwards: uninstall the test app (`dev/remove`), keep the IPK on the PC, restore the recorded foreground app, and check auto updates are still off and Quick Start+ is still on.

## N3 results (LG webOS 5.6.0, 14 Dec 2026, channel rayj 1080p60, 48 kHz AAC)

These come from one launch that played the channel full screen for 337 s, then exited on Back.

| Measure | Result |
|---|---|
| Launch request to first frame (NDL `PLAYING` callback) | **5.7 s**: 1.06 s for the process to start, 0.48 s window, 0.57 s daemon channel lookup, 0.54 s master playlist, 0.68 s first segment, 0.47 s first AAC decode, **1.8 s `NDL_DirectMediaLoad`** |
| Video | 20,236 frames fed in 337.2 s = **60.02 fps** average (59.5 to 60.5 per 5 s window). 0 stalls, 0 NDL video errors. NDL render queue 0 to 3 frames |
| Decoder errors | NDL video 0, NDL audio 0, AAC decode 0, TS continuity 0, discontinuities 0 |
| Live playlist | 170 reloads (0 stale), 172 segments, 0 sequence gaps, 0 network errors. It stayed at the live edge; about 7 to 8 s were buffered ahead |
| A/V sync (pipeline estimate: video shown minus audio played) | first-minute mean -58.2 ms, last-minute mean -57.5 ms, **drift +0.7 ms over 5.6 min**, range -110 to -7 ms |
| NDL audio clock vs wall clock | first-minute +146.6 ms, last-minute +146.8 ms, **drift 0.2 ms** (no rate mismatch) |
| Resources | **17.3 % of one core** on average (16 to 19 %), **VmRSS 52 to 54 MB** (VmHWM 54.7 MB). The headless pipeline alone (no NDL or SDL) used 8.6 % and 18 MB |
| Back key | scancode **482**, sym 0. Exit is clean: NDL unload callback, then `NDL_DirectMediaUnload` returns 0 |

The A/V offset is estimated inside the pipeline from NDL's audio buffer level and render queue. Nobody measured it acoustically. A steady offset of about -60 ms can be trimmed with `vlead_ms`.

## Next

- **On the TV:** install 0.5.0 (it is not installed yet) and check, in short bursts once the screen is free: first paint and image load times under the TV's load, `key->present` with real thumbnails, RSS with the 24 MB image cache, chat over video, and that the daemon's `/img` cache does not disturb the web app.
- Deploy the daemon with `channelBatch` in a later session (optional: the app works with the current daemon).
- Launch-to-play from the home bar, dirty-rect texture updates if needed, adaptive variant switching on stalls, sending chat.
