#!/usr/bin/env bash
# Generate a local test stream for scripts/livesim.py: 12 x 2 s segments at 1080p60, then 12 at 720p60 (continuous
# timestamps), H.264 + 44.1 kHz AAC, ffmpeg test pattern. Usage: livesim-gen.sh <dir>
set -euo pipefail
D=${1:?dir}; mkdir -p "$D/segs"; rm -f "$D"/segs/*.ts
enc() { ffmpeg -loglevel error -f lavfi -i "testsrc2=size=$1:rate=60" -f lavfi -i "sine=frequency=$2:sample_rate=44100" -t 24 \
  -c:v libx264 -preset ultrafast -g 120 -keyint_min 120 -sc_threshold 0 -b:v 3M -pix_fmt yuv420p -c:a aac -ac 2 -ar 44100 \
  -output_ts_offset "$3" -f segment -segment_time 2 -segment_format mpegts -segment_list /dev/null "$D/segs/$4%03d.ts"; }
enc 1920x1080 440 0 a
enc 1280x720 660 24 b
i=0; for f in "$D"/segs/a*.ts "$D"/segs/b*.ts; do mv "$f" "$(printf '%s/segs/s%03d.ts' "$D" $i)"; i=$((i+1)); done
echo "$i segments in $D/segs"
