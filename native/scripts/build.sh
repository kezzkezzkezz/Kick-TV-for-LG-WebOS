#!/usr/bin/env bash
# Build kickplayer for the LG TV (armv7 soft-float ABI, glibc 2.28) and pack the IPK.
# Needs: rustup target armv7-unknown-linux-gnueabi, cargo-zigbuild, zig (pip ziglang),
# and sysroot/link (in native/) with the TV's libSDL2.so, libSDL2_ttf.so, libNDL_directmedia.so (copied from the TV's /usr/lib).
# The TV's fonts are read at run time from /usr/share/fonts; nothing from the TV is packed.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
APP=com.tvcontrol.nativeplayer
( cd player && RUSTFLAGS="-C target-feature=-soft-float,+vfp4,+neon,+thumb2 -C target-cpu=cortex-a55" \
    cargo zigbuild --release --target armv7-unknown-linux-gnueabi.2.28 --target-dir target-tv )
cargo build --release -p ipkpack
STAGE=$ROOT/pkg/$APP
mkdir -p "$STAGE"
cp player/webos/appinfo.json "$STAGE/"
cp player/target-tv/armv7-unknown-linux-gnueabi/release/kickplayer "$STAGE/"
chmod 755 "$STAGE/kickplayer"
for i in icon.png largeIcon.png; do if [ -f "player/webos/$i" ]; then cp "player/webos/$i" "$STAGE/$i"; fi; done
for i in icon.png largeIcon.png; do [ -f "$STAGE/$i" ] || echo "note: add $STAGE/$i (80x80 / 130x130 PNG) before packing"; done
VER=$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' player/webos/appinfo.json)
target/release/ipkpack "$STAGE" "pkg/${APP}_${VER}_arm.ipk"
