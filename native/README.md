# Kick TV native player (milestone N3)

The native Rust player for rooted LG webOS 5 TVs. It has no JS, Python or Node. Give it a live Kick channel slug and it plays the channel full screen:

- **Channel lookup:** asks the boot daemon (`kick-daemon`, `POST http://127.0.0.1:8787/rpc/channel`) for the channel's playback URL.
- **Stream:** fetches the HLS master playlist over rustls, picks the 1080p60 variant by default, and follows the live media playlist. It reloads about once per 2 s segment and fetches each new segment once, in order.
- **Demux:** splits the MPEG-TS segments into H.264 access units and ADTS AAC, unwraps 33-bit PTS and re-bases the timeline after a discontinuity.
- **Video:** sends H.264 to the TV's hardware decoder through `libNDL_directmedia` (`NDL_DirectVideoPlay`).
- **Audio:** decodes AAC in software with symphonia, because NDL on webOS 5 takes no AAC. The 16-bit stereo PCM goes to `NDL_DirectAudioPlay` at the stream's rate (44.1 or 48 kHz).
- **Pacing:** a feeder thread keeps NDL's audio buffer topped up against a wall clock. Once audio is playing, video follows the audio clock: played position = end of fed PCM minus NDL's buffered bytes.
- **Screen:** an SDL2 window (the TV's own SDL 2.0.10 LG fork) shows a 5 s title OSD, then stays transparent over the video plane.
- **Keys:** **OK** toggles a stats line, and **Back** (scancode 482) exits cleanly: NDL unload, SDL quit.

## Layout

| Path | What |
|---|---|
| `player/` | the `kickplayer` crate (`src/hls.rs` playlists + fetch loop, `ts.rs` demuxer, `aac.rs` decoder, `player.rs` pipeline + pacer, `tv.rs` SDL/NDL front end, `main.rs` config, metrics, headless mode) |
| `player/webos/appinfo.json` | test app id `com.tvcontrol.nativeplayer` (`type: native`) |
| `ipkpack/` | small Rust IPK packer (replaces the spike's Python packer); it adds `usr/palm/packages/<id>/packageinfo.json`, without which webOS rejects the IPK |
| `scripts/build.sh` | builds the TV binary and the IPK |

Not in git: `sysroot/` (the TV's own `libSDL2`, `libSDL2_ttf` and `libNDL_directmedia`, copied from the TV's `/usr/lib` for linking), `testdata/seg.ts` (one live Kick segment for the demux/decode tests, which skip if it's absent), icons, and any build output.

## Build

The TV is ARMv7 with the **soft-float ABI** (`/lib/ld-linux.so.3`) and glibc 2.28. You need rustc 1.100 stable, `cargo-zigbuild` and zig 0.17.1 (`pip install ziglang`).

    rustup target add armv7-unknown-linux-gnueabi
    ./scripts/build.sh            # -> pkg/com.tvcontrol.nativeplayer_<ver>_arm.ipk

The build passes `RUSTFLAGS="-C target-feature=-soft-float,+vfp4,+neon,+thumb2 -C target-cpu=cortex-a55"` so it uses hardware floating point but keeps the soft-float calling convention. AAC decode is about 7x faster that way.

Desktop tests and a headless run don't need the TV libraries:

    cd player && cargo test --no-default-features
    cargo run --release --no-default-features -- --headless --url-file pb.txt --runsecs 60

## Run on the TV

    luna-send -n 8 -f luna://com.webos.appInstallService/dev/install '{"id":"com.tvcontrol.nativeplayer","ipkUrl":"/tmp/np.ipk","subscribe":true}'
    luna-send -n 1 -f luna://com.webos.applicationManager/launch '{"id":"com.tvcontrol.nativeplayer","params":{"slug":"<channel>"}}'
    luna-send -n 3 -f luna://com.webos.appInstallService/dev/remove '{"id":"com.tvcontrol.nativeplayer","subscribe":true}'

- **Logs:** `/tmp/kickplayer.log` gets one `STAT` line every 5 s and a `SUMMARY` block on exit. The playback URL's token is never logged.
- **Tuning:** an optional `tune` file in the app folder takes `key=value` lines: `height`, `start_back`, `alead_ms`, `vlead_ms`, `vclock=wall|audio`, `runsecs` (an auto-exit safety net for tests) and `slug`.
- **Headless:** `kickplayer --headless --slug <channel>` runs the network, demux, decode and pacing parts from a root shell without touching the screen.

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

- **Start-up:** call `NDL_DirectMediaInit`/`Load` in parallel with the network work. The rate is known from the first ADTS header, about 1 s in. Starting at the live edge (`start_back=1`) would also help. Together these should get first frame to about 3 s.
- **N4:** browse and following UI (SDL + TTF) on top of the daemon's `browse`/`channel`/`getState`, with launch-to-play from the home bar.
- Adaptive variant switching on stalls, and chat overlay later.
