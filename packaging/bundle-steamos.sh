#!/usr/bin/env bash
# Build a single-file installer on an x86-64 Linux development machine.
set -euo pipefail
cd "$(dirname -- "$0")/.."
binary=${1:-target/release/simple-media}
out=${2:-dist/install-simple-media-steamos.sh}
if ! LC_ALL=C readelf -h "$binary" | grep -q 'Machine:.*X86-64'; then
    echo 'Expected a Linux x86-64 simple-media executable.' >&2
    exit 1
fi
mkdir -p "$(dirname -- "$out")"
temp=$(mktemp "${out}.XXXXXX")
trap 'rm -f -- "$temp"' EXIT
{
    printf '%s\n' '#!/usr/bin/env bash' "digest=$(sha256sum < "$binary" | cut -d' ' -f1)"
    cat <<'INSTALLER'
# Simple Media for SteamOS. Run as the regular desktop user in Konsole.
# The app is embedded. Distrobox downloads Ubuntu and playback dependencies.
set -euo pipefail
umask 077
fail() { echo "$*" >&2; exit 1; }
[[ $EUID != 0 ]] || fail 'Run without sudo from SteamOS Desktop Mode.'
[[ $(uname -m) == x86_64 ]] || fail 'This installer requires x86-64 SteamOS.'
case ${1:-} in
    ""|--desktop-autostart) ;;
    *) fail 'Usage: bash install-simple-media-steamos.sh [--desktop-autostart]' ;;
esac
for tool in distrobox podman sha256sum gzip base64; do
    command -v "$tool" >/dev/null || fail "Missing $tool. Check for SteamOS updates and try again from Desktop Mode."
done
export DBX_CONTAINER_MANAGER=podman
box=simple-media-ubuntu-2604
lib="$HOME/.local/lib/simple-media-steamos"
apps="$HOME/.local/share/applications"
launcher="$HOME/.local/bin/simple-media-steamos"
mkdir -p "$lib" "$apps" "$HOME/.local/bin"
stage=$(mktemp -d "$lib/install.XXXXXX")
trap 'rm -rf -- "$stage"' EXIT
sed '1,/^__SIMPLE_MEDIA_BINARY__$/d' "$0" | base64 --decode | gzip -dc > "$stage/simple-media"
[[ $(sha256sum < "$stage/simple-media" | cut -d' ' -f1) == "$digest" ]] || fail 'Damaged installer. Copy the file again.'
chmod 755 "$stage/simple-media"

cd "$HOME"
if ! podman container exists "$box"; then
    echo 'Creating the Simple Media Distrobox. This needs an internet connection.'
    distrobox create --yes --name "$box" --image docker.io/library/ubuntu:26.04
fi
echo 'Installing mpv, FFmpeg and graphics libraries inside the Ubuntu container.'
# Only the packages inside the rootless container require elevated privileges.
cat > "$stage/setup" <<'SETUP'
    set -eu
    . /etc/os-release
    if [[ "$ID" != ubuntu || "$VERSION_ID" != 26.04 ]]; then
        echo "Expected the Simple Media Ubuntu 26.04 container." >&2
        exit 1
    fi
    sudo env DEBIAN_FRONTEND=noninteractive apt-get update
    sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        mpv ffmpeg udisks2 util-linux coreutils ca-certificates fonts-dejavu-core \
        libxkbcommon-x11-0 libxkbcommon0 libwayland-client0 libfontconfig1 libudev1 \
        libegl1 libgles2 libgl1 libxcursor1 libxi6 libx11-xcb1 libxrandr2 \
        libgl1-mesa-dri mesa-va-drivers mesa-vulkan-drivers
    command -v mpv
    command -v ffprobe
    "$1" version
SETUP
distrobox enter --name "$box" -- /bin/bash "$stage/setup" "$stage/simple-media"

cat > "$stage/launcher" <<'LAUNCH'
#!/usr/bin/env bash
set -eu
umask 077
# Steam's host library paths can interfere with Podman and the container's driver stack.
unset LD_PRELOAD LD_LIBRARY_PATH SIMPLE_MEDIA_MANAGED
export DBX_CONTAINER_MANAGER=podman
cd "$HOME"
app="$HOME/.local/lib/simple-media-steamos/simple-media"
run=(distrobox enter --name simple-media-ubuntu-2604 --no-tty -- "$app")
if [[ ${1:-} == --desktop-autostart ]]; then
    "${run[@]}" enabled || exit 0
    shift
fi
exec "${run[@]}" "$@"
LAUNCH
mv -f "$stage/simple-media" "$lib/simple-media"
install -m 755 "$stage/launcher" "$launcher"
write_entry() {
    printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=Simple Media' \
        "Exec=\"$launcher\"${1:-}" 'Icon=video-x-generic' 'Terminal=false' 'Categories=AudioVideo;Player;'
}
write_entry > "$apps/simple-media-steamos.desktop"
if [[ ${1:-} == --desktop-autostart ]]; then
    mkdir -p "$HOME/.config/autostart"
    write_entry ' --desktop-autostart' > "$HOME/.config/autostart/simple-media-steamos.desktop"
fi
echo 'Installed. Open Simple Media from the applications menu.'
echo "To use Gaming Mode, add Simple Media to Steam as a non-Steam game. Launcher: $launcher"
exit 0
__SIMPLE_MEDIA_BINARY__
INSTALLER
    gzip -c -6 < "$binary" | base64
} > "$temp"
chmod 755 "$temp"
mv -f -- "$temp" "$out"
echo "Created $out"
