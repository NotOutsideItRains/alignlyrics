#!/bin/sh
# Builds AlignLyrics if needed, starts it and opens it in the browser. For a Linux computer with a screen.
# A server without one is set up with install-server.sh instead.
cd "$(dirname "$0")" || exit 1
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
command -v cargo >/dev/null || { echo "Rust is needed: https://rustup.rs"; exit 1; }
command -v ffmpeg >/dev/null || { echo "ffmpeg is needed: sudo apt install ffmpeg"; exit 1; }
export CARGO_TARGET_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/alignlyrics-build"
exec cargo run --release -- serve --open --lan
