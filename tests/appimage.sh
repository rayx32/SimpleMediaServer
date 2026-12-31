#!/usr/bin/env bash
# Exercise the actual AppImage without FUSE or a display.
set -euo pipefail
image=$(realpath "$1")
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
cd "$dir"
export HOME="$dir/home" SIMPLE_MEDIA_HOME="$dir/data"
mkdir -p "$HOME"
unset LD_LIBRARY_PATH SIMPLE_MEDIA_MPV
"$image" --appimage-extract-and-run version
"$image" --appimage-extract > /dev/null
mv squashfs-root 'Simple Media.AppDir'
app="$PWD/Simple Media.AppDir"
desktop-file-validate "$app/simple-media.desktop"
test -s "$app/simple-media.svg"
test -s "$app/usr/lib/libjack.so.0"
for package in mpv ffmpeg; do
    test -s "$app/usr/share/doc/$package/copyright"
done
"$app/AppRun" version
ffmpeg -v error -f lavfi -i color=size=64x64:rate=5 -t 1 -c:v mpeg4 sample.mp4
test "$("$app/usr/bin/ffprobe" -v error -show_entries stream=codec_name -of csv=p=0 sample.mp4)" = mpeg4
"$app/usr/bin/mpv" --no-config --version
"$app/usr/bin/mpv" --no-config --vo=null --ao=null --no-ytdl --no-load-scripts \
    --no-resume-playback --no-save-position-on-quit -- sample.mp4
echo 'AppImage launcher, media probe and playback passed.'
