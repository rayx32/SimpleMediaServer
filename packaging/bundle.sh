#!/usr/bin/env bash
# Package the tested ARM64 build into a single offline app installer.
set -euo pipefail
cd "$(dirname "$0")/.."
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
mkdir -p dist "$temp/packaging"
cp "${1:-target/aarch64-unknown-linux-gnu/release/simple-media}" "$temp/simple-media-arm64"
cp install.sh "$temp/"
cp packaging/{session-start,*.service} "$temp/packaging/"
(cd "$temp"; sha256sum simple-media-arm64 > SHA256SUMS)
package=dist/install-simple-media-pi.sh
cat > "$package" <<'HEADER'
#!/usr/bin/env bash
# Simple Media for Raspberry Pi OS Desktop, ARM64
# The following archive contains the native binary and installation files.
set -euo pipefail
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
sed '1,/^__SIMPLE_MEDIA_ARCHIVE__$/d' "$0" | base64 -d | tar -xzf - -C "$temp"
if [[ ${1:-} == --extract ]]; then
    mkdir -p simple-media-installer
    cp -R "$temp"/. ./simple-media-installer/
else
    bash "$temp/install.sh" "$@"
fi
exit 0
__SIMPLE_MEDIA_ARCHIVE__
HEADER
tar -C "$temp" -czf - . | base64 >> "$package"
chmod +x "$package"
