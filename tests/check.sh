#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
python3 tests/mpv.py -v
TEST_BINARY="$PWD/target/debug/simple-media-server" python3 tests/service.py -v
python3 tests/roles.py -v
bash tests/installer.sh
if [[ $(uname -sm) == 'Linux x86_64' && $EUID != 0 ]]; then
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    bash packaging/bundle-steamos.sh target/debug/simple-media "$dir/installer.sh"
    bash tests/steamos.sh "$dir/installer.sh" target/debug/simple-media
fi
