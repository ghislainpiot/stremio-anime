#!/usr/bin/env bash
# Regenerate the in-player notice with librsvg, DejaVu Sans and FFmpeg with libx264.
set -euo pipefail
cd "$(dirname "$0")/../crates/stremio-anime/media"
# A single held frame gives the converter a duration without advancing the
# native player's episode clock. Keep the hold as long as a playback ticket.
rsvg-convert message.svg | ffmpeg -v error -y -f image2pipe -framerate 1/1800 -i - \
    -frames:v 1 -an -pix_fmt yuv420p -c:v libx264 -threads 1 -preset slow \
    -qp 23 -bf 0 -video_track_timescale 1000 -movflags +faststart message.mp4
