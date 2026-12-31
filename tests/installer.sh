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
build="${TEST_BIN_DIR:-$root/target/debug}"
bash "$root/packaging/bundle.sh" "$build" "$dir/installer.sh"
bash installer.sh --autologin
bash installer.sh
for name in simple-media simple-media-client simple-media-server; do
    cmp "$build/$name" "$HOME/.local/bin/$name"
done
for role in server client; do
    grep -Fq "ExecStart=\"%h/.local/bin/simple-media-$role\"" "$HOME/.config/systemd/user/simple-media-$role.service"
done
test "$(grep -c 'simple-media-session' "$HOME/.config/labwc/autostart")" -eq 1
grep -q 'existing command' "$HOME/.config/labwc/autostart"
grep -q 'sudo raspi-config nonint do_boot_behaviour B4' calls
grep -q 'sudo apt-get install .*mpv ffmpeg .*libegl-mesa0 .*libgl1-mesa-dri libwayland-egl1' calls
grep -q 'systemctl --user enable simple-media-server.service' calls
grep -q 'systemctl --user restart simple-media-client.service' calls
test -s "$HOME/.local/share/applications/simple-media.desktop"
test -x "$HOME/.local/bin/simple-media-session"
"$HOME/.local/bin/simple-media-session"
grep -q 'systemctl --user start simple-media-client.service' calls
grep -q '^ExecCondition=.*enabled' "$HOME/.config/systemd/user/simple-media-client.service"
"$HOME/.local/bin/simple-media" enabled
echo 'Installer simulation passed.'
