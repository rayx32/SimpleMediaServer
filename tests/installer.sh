#!/bin/bash
# Check installation and repeated upgrades without administering the test host.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
cd "$dir"
export HOME="$dir/home" XDG_RUNTIME_DIR="$dir" DISPLAY=":999" PATH="$dir/mock:$PATH"
export SIMPLE_MEDIA_HOME="$HOME/.local/share/simple-media"
mkdir -p "$HOME/.config/labwc" mock
echo '# existing command' > "$HOME/.config/labwc/autostart"
cat >mock/record <<'SCRIPT'
#!/bin/bash
echo "$(basename "$0") $*" >>"$XDG_RUNTIME_DIR/calls"
SCRIPT
cat >mock/dpkg <<'SCRIPT'
#!/bin/bash
echo arm64
SCRIPT
chmod +x mock/record mock/dpkg
for op in sudo systemctl labwc raspi-config;do ln -s record "mock/$op";done
cp "${TEST_BINARY:-$root/target/debug/simple-media}" simple-media-arm64
sha256sum simple-media-arm64 > SHA256SUMS
cp -R "$root/packaging" .
cp "$root/install.sh" .
bash install.sh --autologin
bash install.sh
test "$(grep -c 'simple-media-session' "$HOME/.config/labwc/autostart")" -eq 1
grep -q 'existing command' "$HOME/.config/labwc/autostart"
grep -q 'sudo raspi-config nonint do_boot_behaviour B4' calls
grep -q 'systemctl --user enable simple-media-server.service' calls
grep -q 'systemctl --user restart simple-media-client.service' calls
test -s "$HOME/.local/share/applications/simple-media.desktop"
test -x "$HOME/.local/bin/simple-media-session"
"$HOME/.local/bin/simple-media-session"
grep -q 'systemctl --user start simple-media-client.service' calls
grep -q '^ExecCondition=.*enabled' "$HOME/.config/systemd/user/simple-media-client.service"
"$HOME/.local/bin/simple-media" enabled
echo 'Installer simulation passed.'
