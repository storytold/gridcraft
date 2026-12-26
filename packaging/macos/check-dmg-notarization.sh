#!/usr/bin/env bash
# Check the shipped app, since validating a stapled ticket can succeed even
# when one architecture fails the launcher's notarized requirement.
set -euo pipefail

mountpoint="$(mktemp -d)"
trap 'rmdir "$mountpoint"' EXIT
hdiutil attach -readonly -nobrowse -mountpoint "$mountpoint" "$1"
trap 'hdiutil detach "$mountpoint" && rmdir "$mountpoint"' EXIT

app="$mountpoint/GridCraft.app"
codesign --verify --all-architectures --verbose=2 -R=notarized "$app"
