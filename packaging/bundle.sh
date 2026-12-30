#!/usr/bin/env bash
# Package the tested ARM64 build into a single offline app installer.
set -euo pipefail
cd "$(dirname "$0")/.."
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
build="${1:-target/aarch64-unknown-linux-gnu/release}"
package="${2:-dist/install-simple-media-pi.sh}"
mkdir -p "$(dirname "$package")" "$temp/packaging" "$temp/bin"
cp "$build"/{simple-media,simple-media-server,simple-media-client} "$temp/bin/"
cp install.sh "$temp/"
cp packaging/{session-start,*.service} "$temp/packaging/"
(cd "$temp"; sha256sum bin/simple-media* > SHA256SUMS)
cat > "$package" <<'HEADER'
#!/usr/bin/env bash
# Simple Media for Raspberry Pi OS Desktop, ARM64
# The following archive contains the native executables and installation files.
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
