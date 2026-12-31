#!/usr/bin/env bash
# Compile the native adaptive icon when Xcode supports Icon Composer.
# Keep the original ICNS for older macOS releases and toolchains.
set -euo pipefail

APP="$1"
SOURCE="$2"
NAME="$3"

VERSION="$(xcodebuild -version 2>/dev/null || true)"
MAJOR="$(printf '%s\n' "$VERSION" |
    awk '/^Xcode / {split($2,v,"."); print v[1]; exit}')"

if [[ ! "$MAJOR" =~ ^[0-9]+$ ]] || [[ "$MAJOR" -lt 26 ]]; then
    echo "Adaptive icon unavailable; retaining legacy ICNS"
    exit 0
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

xcrun actool "$SOURCE" \
    --compile "$WORK" \
    --platform macosx \
    --minimum-deployment-target "${MACOSX_DEPLOYMENT_TARGET:-11.0}" \
    --app-icon "$NAME" \
    --output-partial-info-plist "$WORK/IconInfo.plist" \
    --output-format human-readable-text \
    --notices \
    --warnings

test -s "$WORK/Assets.car"

ICON_NAME="$(plutil -extract CFBundleIconName raw \
    -o - "$WORK/IconInfo.plist")"

test "$ICON_NAME" = "$NAME"

cp "$WORK/Assets.car" "$APP/Contents/Resources/Assets.car"

plutil -insert CFBundleIconName -string "$ICON_NAME" \
    "$APP/Contents/Info.plist"

plutil -lint "$APP/Contents/Info.plist"
echo "Adaptive icon installed: $NAME"
