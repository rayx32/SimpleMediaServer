#!/usr/bin/env bash
# Package the combined launcher and its playback tools on x86-64 Ubuntu.
set -euo pipefail
cd "$(dirname -- "$0")/.."
binary=${1:-target/release/simple-media}
out=${2:-dist/simple-media-linux-x64.AppImage}
if ! LC_ALL=C readelf -h "$binary" | grep -q 'Machine:.*X86-64'; then
    echo 'Expected a Linux x86-64 simple-media executable.' >&2
    exit 1
fi
for tool in /usr/bin/mpv /usr/bin/ffprobe; do
    [[ -x "$tool" ]] || { echo "Install mpv and ffmpeg before packaging." >&2; exit 1; }
done
mkdir -p "$(dirname -- "$out")"
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
fetch() {
    curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 "$1" -o "$stage/$2"
    echo "$3  $stage/$2" | sha256sum -c -
}
fetch https://github.com/linuxdeploy/linuxdeploy/releases/download/1-alpha-20251107-1/linuxdeploy-x86_64.AppImage \
    linuxdeploy c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d
fetch https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
    runtime 2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
chmod +x "$stage/linuxdeploy"
cp crates/client/ui/icons/brand.svg "$stage/simple-media.svg"
share="$stage/AppDir/usr/share"
mkdir -p "$share/doc/simple-media"
cp -a /usr/share/common-licenses "$share/"
cp crates/client/ui/fonts/LICENSE.txt "$share/doc/simple-media/Inter.txt"
dpkg-query -W -f='${Package} ${Version} https://launchpad.net/ubuntu/+source/${source:Package}/${source:Version}\n' \
    mpv ffmpeg > "$share/doc/simple-media/playback-sources.txt"
# linuxdeploy excludes JACK by default, but both Ubuntu tools link to it even
# when the desktop uses PulseAudio or PipeWire.
export ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=1
export LDAI_RUNTIME_FILE="$stage/runtime" LDAI_OUTPUT="$stage/simple-media.AppImage"
"$stage/linuxdeploy" --appdir "$stage/AppDir" \
    --executable "$binary" --executable /usr/bin/mpv --executable /usr/bin/ffprobe \
    --library /usr/lib/x86_64-linux-gnu/libjack.so.0 \
    --desktop-file packaging/appimage/simple-media.desktop --icon-file "$stage/simple-media.svg" \
    --custom-apprun packaging/appimage/AppRun --output appimage
mv -f -- "$LDAI_OUTPUT" "$out"
echo "Created $out"
