#!/usr/bin/env bash
# Package an unsigned iOS device .app bundle as an unsigned .ipa for
# sideloading tools (AltStore, SideStore, ...) that re-sign it locally with a
# personal Apple ID. No signing credentials are used here.
#
# Usage:
#   scripts/package-ios-ipa.sh <path/to/RynthVX.app> [output-dir]
#
# Environment:
#   RYNTHVX_IPA_NAME  Output file name (default: RynthVX-<version>-unsigned.ipa)
set -euo pipefail

APP_PATH="${1:-target/ios-app/Release-iphoneos/RynthVX.app}"
OUT_DIR="${2:-build/ios-device}"

fail() {
  echo "error: $*" >&2
  exit 1
}

[ "$(uname -s)" = "Darwin" ] || fail "IPA packaging requires macOS (ditto/zip)"
[ -d "$APP_PATH" ] || fail "app bundle not found: $APP_PATH"
APP_NAME="$(basename "$APP_PATH")"
[ -f "$APP_PATH/Info.plist" ] || fail "missing Info.plist in $APP_PATH"
EXECUTABLE="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$APP_PATH/Info.plist" 2>/dev/null || true)"
[ -n "$EXECUTABLE" ] || fail "CFBundleExecutable missing from $APP_PATH/Info.plist"
[ -x "$APP_PATH/$EXECUTABLE" ] || fail "app executable $EXECUTABLE missing from $APP_PATH"
VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP_PATH/Info.plist" 2>/dev/null || echo 0)"
BUILD="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$APP_PATH/Info.plist" 2>/dev/null || echo 0)"
# Refuse to package a simulator build as a sideloadable device app.
if /usr/libexec/PlistBuddy -c 'Print :DTPlatformName' "$APP_PATH/Info.plist" >/dev/null 2>&1; then
  PLATFORM="$(/usr/libexec/PlistBuddy -c 'Print :DTPlatformName' "$APP_PATH/Info.plist")"
  [ "$PLATFORM" = "iphoneos" ] || fail "expected an iphoneos app, got DTPlatformName=$PLATFORM"
fi

IPA_NAME="${RYNTHVX_IPA_NAME:-RynthVX-${VERSION}-${BUILD}-unsigned.ipa}"
mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
STAGE="$(mktemp -d "${TMPDIR:-/tmp}/rynthvx-ipa.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/Payload"
cp -R "$APP_PATH" "$STAGE/Payload/"

IPA_PATH="$OUT_DIR/$IPA_NAME"
rm -f "$IPA_PATH"
(
  cd "$STAGE"
  zip -qry "$IPA_PATH" Payload
)
[ -s "$IPA_PATH" ] || fail "IPA was not produced at $IPA_PATH"
echo "IPA_PATH=$IPA_PATH"
echo "IPA_BYTES=$(stat -f%z "$IPA_PATH")"
