#!/usr/bin/env bash
# Exercise the exact release installer without touching Steam or creating containers.
set -euo pipefail
installer=$(realpath "$1")
binary=$(realpath "$2")
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
export HOME="$dir/home" SIMPLE_MEDIA_HOME="$dir/data" PATH="$dir/mock:$PATH"
mkdir -p "$HOME" "$dir/mock"
cat > "$dir/mock/podman" <<'SCRIPT'
#!/usr/bin/env bash
[[ "$*" == "container exists simple-media-ubuntu-2604" ]]
SCRIPT
cat > "$dir/mock/distrobox" <<'SCRIPT'
#!/usr/bin/env bash
set -eu
[[ $1 == enter && $2 == --name && $3 == simple-media-ubuntu-2604 ]]
shift 3
if [[ $1 == --no-tty ]]; then
    shift
fi
[[ $1 == -- ]]
shift
if [[ $1 == /bin/bash ]]; then
    # Skip dependency installation inside the container.
    bash -n "$2"
    exec "$3" version
fi
exec "$@"
SCRIPT
chmod +x "$dir/mock/"*
bash "$installer"
lib="$HOME/.local/lib/simple-media-steamos/simple-media"
launcher="$HOME/.local/bin/simple-media-steamos"
autostart="$HOME/.config/autostart/simple-media-steamos.desktop"
cmp "$binary" "$lib"
test ! -e "$autostart"
grep -Fq "Exec=\"$launcher\"" "$HOME/.local/share/applications/simple-media-steamos.desktop"
"$launcher" version
bash "$installer" --desktop-autostart
cmp "$binary" "$lib"
grep -Fq "Exec=\"$launcher\" --desktop-autostart" "$autostart"
"$launcher" --desktop-autostart version
echo 'SteamOS installer simulation passed.'
