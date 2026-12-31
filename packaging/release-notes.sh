#!/usr/bin/env bash
# Run from the tagged checkout with the full Git history.
set -euo pipefail
tag=${1:?Specify a release tag}
ref="refs/tags/$tag"
previous=$(git describe --tags --match 'v[0-9]*' --abbrev=0 "$ref^" 2>/dev/null || true)
notes="docs/releases/$tag.md"

if [[ -s "$notes" ]]; then
    cat "$notes"
elif [[ $(git cat-file -t "$ref") == tag ]]; then
    git for-each-ref --format='%(contents)' "$ref"
else
    printf "### What's new in %s\n\n" "$tag"
    git log --no-merges --format='- %s (%h)' "${previous:+$previous..}$ref"
fi

printf '\n### Playback versions\n\n'
printf 'Windows and macOS setup uses [mpv %s](https://github.com/mpv-player/mpv/releases/tag/v%s). ' "$MPV_VERSION" "$MPV_VERSION"
printf 'The Linux AppImage includes mpv %s. The Linux tarball uses the distribution package.\n' "$APPIMAGE_MPV"
if [[ -n "$previous" ]]; then
    printf '\n[Full changelog](https://github.com/%s/compare/%s...%s)\n' "$GITHUB_REPOSITORY" "$previous" "$tag"
fi
