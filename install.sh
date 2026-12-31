#!/usr/bin/env bash
# Install for the desktop user. Only OS dependencies and optional autologin use sudo.
set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")"
if [[ $EUID == 0 ]]; then
    echo 'Run this as your desktop user, without sudo.' >&2; exit 1
fi
case ${1:-} in
    --autologin) command -v raspi-config >/dev/null || { echo 'The autologin option needs Raspberry Pi OS.' >&2; exit 1; };;
    ""|--no-launch) ;;
    *) echo 'Usage: bash install.sh [--autologin | --no-launch]' >&2; exit 1;;
esac
command -v apt-get >/dev/null || { echo "This installer is for Raspberry Pi OS Desktop or Debian-based Linux."; exit 1; }
bin="$HOME/.local/bin"
units="$HOME/.config/systemd/user"
apps="$HOME/.local/share/applications"
startup="$HOME/.config/autostart"
mkdir -p "$bin" "$units" "$apps" "$startup"
if [[ -f bin/simple-media-server ]]; then
    [[ $(dpkg --print-architecture) == arm64 ]] || { echo "Use 64-bit Raspberry Pi OS Desktop (Bookworm or newer)."; exit 1; }
    sha256sum -c SHA256SUMS
    build=bin
else
    build=target/release
fi
if [[ ${1:-} == --autologin ]]; then
    echo 'This option enables automatic desktop login. Anyone with physical access can use that account.'
fi
sudo apt-get update
sudo apt-get install -y --no-install-recommends mpv ffmpeg udisks2 util-linux fonts-dejavu-core \
    libxkbcommon-x11-0 libxkbcommon0 libwayland-client0 libfontconfig1 libudev1 \
    libegl1 libegl-mesa0 libgles2 libgl1 libgl1-mesa-dri libwayland-egl1 \
    libxcursor1 libxi6 libx11-xcb1 libxrandr2 ca-certificates
if [[ "$build" == target/* ]]; then
    sudo apt-get install -y --no-install-recommends build-essential pkg-config libudev-dev libfontconfig1-dev libxkbcommon-dev curl
    export PATH="$HOME/.cargo/bin:$PATH"
    if ! command -v cargo >/dev/null; then
        curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
    fi
    cargo build --workspace --locked --release -j "${CARGO_BUILD_JOBS:-2}"
fi
# Verify all three programs before replacing any current executable.
programs=(simple-media-server simple-media-client simple-media)
for name in "${programs[@]}"; do
    install -m 755 "$build/$name" "$bin/$name.new"
    "$bin/$name.new" version
done
for name in "${programs[@]}"; do
    mv -f "$bin/$name.new" "$bin/$name"
done
install -m 755 packaging/session-start "$bin/simple-media-session"
install -m 644 packaging/*.service "$units/"
desktop_entry() {
    printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=Simple Media' "Exec=\"$1\"" 'Icon=video-x-generic' 'Terminal=false' 'Categories=AudioVideo;Player;'
}
desktop_entry "$bin/simple-media" > "$apps/simple-media.desktop"
desktop_entry "$bin/simple-media-session" > "$startup/simple-media.desktop"
# Raspberry Pi OS labwc does not always run XDG autostart entries.
if command -v labwc >/dev/null; then
    mkdir -p "$HOME/.config/labwc"
    autostart="$HOME/.config/labwc/autostart"
    hook='"$HOME/.local/bin/simple-media-session" &'
    if ! grep -Fqx "$hook" "$autostart" 2>/dev/null; then
        printf '\n%s\n' "$hook" >> "$autostart"
    fi
fi
if [[ ${1:-} == --autologin ]]; then
    echo 'Enabling automatic desktop login on this Pi.'
    sudo raspi-config nonint do_boot_behaviour B4
fi
systemctl --user daemon-reload
systemctl --user enable simple-media-server.service
systemctl --user restart simple-media-server.service
if [[ ${1:-} != --no-launch && -n ${WAYLAND_DISPLAY:-}${DISPLAY:-} ]]; then
    "$bin/simple-media-session" --install
fi
echo "Installed. Open Simple Media in the applications menu or run ~/.local/bin/simple-media"
echo "The server starts at sign-in. Settings > Start client on boot controls the TV interface."
echo "For unattended startup, use desktop auto-login on the Pi."
