#!/usr/bin/env bash
# Check the build contract used by CI and Docker without touching the repo's target directory.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

stage="$work/target/staged-plugins"
mkdir -p "$stage/old-plugin"
touch "$stage/old-plugin/manifest.yml"

if ! make --no-print-directory -C "$work" -f "$repo_root/Makefile" plugins; then
    echo "staged-plugins: make plugins must succeed without bundled plugin sources or tools" >&2
    exit 1
fi
if [[ ! -d "$stage" || -n "$(ls -A "$stage")" ]]; then
    echo "staged-plugins: make plugins must leave an empty staging directory for Docker" >&2
    exit 1
fi

echo "staged-plugins: an empty staging directory replaces stale bundled files"
