#!/bin/sh
# Installs or updates AlignLyrics as a service on a Debian server. Run as root from this folder:
#   sh install-server.sh                     a fresh server, or an update
#   sh install-server.sh --from <folder>     first install, bringing over what move-to-linux.bat made
set -eu

SOURCE=$(cd "$(dirname "$0")" && pwd)
HOME_DIR=/var/lib/alignlyrics
PROGRAM=/opt/alignlyrics/alignlyrics
BUILD=/var/cache/alignlyrics-build
UNIT=/etc/systemd/system/alignlyrics.service
CONFIG=$HOME_DIR/.config/alignlyrics

FROM=
if [ "${1:-}" = "--from" ]; then
    [ -d "${2:-}" ] || { echo "No such folder: ${2:-}"; exit 1; }
    FROM=$(cd "$2" && pwd)
fi
[ "$(id -u)" = 0 ] || { echo "Run this as root."; exit 1; }
# Accounts already there are never written over.
if [ -n "$FROM" ] && [ -f "$CONFIG/accounts.json" ]; then
    echo "This server already has accounts, so nothing is brought over. Run it without --from to update."
    exit 1
fi
FIRST=yes
[ -f "$UNIT" ] && FIRST=no

echo "== Installing what it needs"
apt-get update
DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends build-essential pkg-config libssl-dev ca-certificates curl unzip ffmpeg chromium chromium-sandbox fonts-noto-core fonts-noto-cjk fonts-noto-color-emoji

# Debian's own yt-dlp is too old for YouTube, which also needs Deno.
case $(uname -m) in
    x86_64) YT=yt-dlp_linux DENO=x86_64 ;;
    aarch64) YT=yt-dlp_linux_aarch64 DENO=aarch64 ;;
    *) echo "Only 64-bit Intel, AMD and ARM are supported."; exit 1 ;;
esac
curl -fsSL -o /usr/local/bin/yt-dlp.part "https://github.com/yt-dlp/yt-dlp/releases/latest/download/$YT"
chmod 755 /usr/local/bin/yt-dlp.part
mv /usr/local/bin/yt-dlp.part /usr/local/bin/yt-dlp
TEMP=$(mktemp -d)
curl -fsSL -o "$TEMP/deno.zip" "https://github.com/denoland/deno/releases/latest/download/deno-$DENO-unknown-linux-gnu.zip"
unzip -oq "$TEMP/deno.zip" -d /usr/local/bin
rm -rf "$TEMP"

if ! command -v cargo >/dev/null && [ ! -x "$HOME/.cargo/bin/cargo" ]; then
    curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
fi
PATH="$HOME/.cargo/bin:$PATH"

echo "== Building AlignLyrics (a while the first time)"
# The ONNX Runtime that gets built in needs glibc 2.38, which is Debian 13. On an older one the
# server is built without it, which only matters if it is to do AI work itself.
FEATURES=
GLIBC=$(getconf GNU_LIBC_VERSION | cut -d' ' -f2)
if [ "$(printf '%s\n2.38\n' "$GLIBC" | sort -V | head -n1)" != 2.38 ]; then
    echo "This is older than Debian 13, so this server can't do AI work, and can't hand out the Linux helper."
    FEATURES="--no-default-features --features load-dynamic"
fi
# The built-in ONNX Runtime also needs AVX, which Celeron and Pentium chips often lack. With it the
# program stops at once with "Illegal instruction".
if [ "$(uname -m)" = x86_64 ] && ! grep -qwm1 avx2 /proc/cpuinfo; then
    echo "This processor has no AVX2, so this server can't do AI work, and can't hand out the Linux helper."
    FEATURES="--no-default-features --features load-dynamic"
fi
CARGO_TARGET_DIR=$BUILD cargo build --release --manifest-path "$SOURCE/Cargo.toml" $FEATURES

echo "== Installing"
id alignlyrics >/dev/null 2>&1 || useradd --system --home-dir "$HOME_DIR" --shell /usr/sbin/nologin alignlyrics
install -d -o alignlyrics -g alignlyrics -m 750 "$HOME_DIR" "$HOME_DIR/library" "$HOME_DIR/models" "$HOME_DIR/.config" "$CONFIG"
if [ -n "$FROM" ]; then
    echo "Bringing over your library, accounts, settings, models and Windows helper"
    [ -d "$FROM/library" ] && cp -r "$FROM/library/." "$HOME_DIR/library/"
    [ -d "$FROM/settings" ] && cp -r "$FROM/settings/." "$CONFIG/"
    [ -d "$FROM/models" ] && cp -r "$FROM/models/." "$HOME_DIR/models/"
    chown -R alignlyrics:alignlyrics "$HOME_DIR"
fi
[ "$FIRST" = no ] || chmod -R o-rwx "$CONFIG"
systemctl stop alignlyrics 2>/dev/null || true
install -d /opt/alignlyrics
install -m 755 "$BUILD/release/alignlyrics" "$PROGRAM"
# The graphics library the program loads from beside itself.
[ -e "$BUILD/release/libwebgpu_dawn.so" ] && install -m 644 "$BUILD/release/libwebgpu_dawn.so" /opt/alignlyrics/

# For the commands that change accounts, which have to run as the service's own user.
cat > /usr/local/bin/alignlyrics <<WRAP
#!/bin/sh
exec runuser -u alignlyrics -- env HOME=$HOME_DIR $PROGRAM "\$@"
WRAP
chmod 755 /usr/local/bin/alignlyrics

# No graphics card here, so AI work is left to lent PCs. The owner can switch it on in the account page.
[ "$FIRST" = no ] || /usr/local/bin/alignlyrics server-ai off

cat > "$UNIT" <<UNITFILE
[Unit]
Description=AlignLyrics
After=network-online.target
Wants=network-online.target

[Service]
User=alignlyrics
Environment=HOME=$HOME_DIR
WorkingDirectory=$HOME_DIR
ExecStart=$PROGRAM serve --folder $HOME_DIR/library --models $HOME_DIR/models --lan
Restart=on-failure
UMask=0027

[Install]
WantedBy=multi-user.target
UNITFILE

# Lyrics videos are filmed by Chromium, whose sandbox a container can block.
if ! (cd /tmp && runuser -u alignlyrics -- env HOME=$HOME_DIR timeout 60 chromium --headless=new --disable-gpu --dump-dom about:blank >/dev/null 2>&1); then
    echo
    echo "WARNING: Chromium doesn't start here, so lyrics videos won't work."
    echo "In Proxmox, open this container's Options > Features, tick Nesting, restart it and run this again."
fi

if ! command -v systemctl >/dev/null || [ ! -d /run/systemd/system ]; then
    echo "systemd isn't running here, so start it yourself: alignlyrics serve --folder $HOME_DIR/library --models $HOME_DIR/models --lan"
    exit 0
fi
systemctl daemon-reload
systemctl enable --now alignlyrics
sleep 3
echo
journalctl -u alignlyrics -n 12 --no-pager -o cat
echo
echo "Done. It starts by itself from now on. To see what it says: journalctl -u alignlyrics -f"
