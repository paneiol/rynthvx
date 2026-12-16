#!/usr/bin/env bash
# Build the unsigned native iOS app shell.
#
# Defaults produce an x86_64 iOS Simulator Debug app that runs natively on
# Intel Macs / GitHub's `macos-26-intel` runner. No signing identity or
# provisioning profile is used. Apple Silicon runners can override the target
# and architecture with aarch64-apple-ios-sim and arm64.
#
# Environment overrides:
#   RYNTHVX_IOS_TARGET         Rust target (default x86_64-apple-ios)
#   RYNTHVX_IOS_CONFIGURATION  Debug or Release (default Debug)
#   RYNTHVX_IOS_SDK            iphonesimulator or iphoneos (default simulator)
#   RYNTHVX_IOS_ARCH           arm64 or x86_64 (default x86_64)
#   RYNTHVX_IOS_CC             iOS clang wrapper (created when CC is unset)
#   RYNTHVX_IOS_DESTINATION    xcodebuild destination override
#   CARGO_JOBS                 Cargo parallelism (default 2)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="${RYNTHVX_IOS_TARGET:-x86_64-apple-ios}"
CONFIGURATION="${RYNTHVX_IOS_CONFIGURATION:-Debug}"
SDK="${RYNTHVX_IOS_SDK:-iphonesimulator}"
ARCH="${RYNTHVX_IOS_ARCH:-x86_64}"
CARGO_JOBS="${CARGO_JOBS:-2}"

[ "$(uname -s)" = "Darwin" ] || { echo "error: iOS app builds require macOS" >&2; exit 1; }
command -v xcodegen >/dev/null 2>&1 || { echo "error: xcodegen is required (brew install xcodegen)" >&2; exit 1; }
command -v xcodebuild >/dev/null 2>&1 || { echo "error: xcodebuild is required" >&2; exit 1; }

# macOS ships bash 3.2, where expanding an empty array under `set -u` is an
# error, so the profile flag stays a plain string.
case "$CONFIGURATION" in
  Debug) PROFILE_DIR=debug; RELEASE_FLAG="" ;;
  Release) PROFILE_DIR=release; RELEASE_FLAG="--release" ;;
  *) echo "error: configuration must be Debug or Release" >&2; exit 1 ;;
esac

if [ -n "${RYNTHVX_IOS_CC:-}" ]; then
  IOS_CC="$RYNTHVX_IOS_CC"
elif [ -n "${CC:-}" ]; then
  IOS_CC="$CC"
else
  IOS_CC="$ROOT/target/ios-app/cc-$TARGET"
  mkdir -p "$(dirname "$IOS_CC")"
  case "$SDK" in
    iphonesimulator) MIN_FLAG=-mios-simulator-version-min=15.0 ;;
    iphoneos) MIN_FLAG=-miphoneos-version-min=15.0 ;;
    *) echo "error: unsupported SDK $SDK" >&2; exit 1 ;;
  esac
  cat >"$IOS_CC" <<EOF
#!/bin/sh
SDK_PATH=\$(xcrun --sdk $SDK --show-sdk-path)
exec clang -arch $ARCH -isysroot "\$SDK_PATH" $MIN_FLAG "\$@"
EOF
  chmod +x "$IOS_CC"
fi

TRIPLE_ENV="$(printf '%s' "$TARGET" | tr '[:lower:]-' '[:upper:]_')"
export CC="$IOS_CC"
export "CARGO_TARGET_${TRIPLE_ENV}_LINKER=$IOS_CC"

echo "==> Building Rust staticlib for $TARGET ($CONFIGURATION)"
(
  cd "$ROOT"
  # shellcheck disable=SC2086 # RELEASE_FLAG is empty or a single flag
  cargo build -p rynthvx-ios-shell --target "$TARGET" -j "$CARGO_JOBS" $RELEASE_FLAG
)
LIB_DIR="$ROOT/target/$TARGET/$PROFILE_DIR"
STATICLIB="$LIB_DIR/librynthvx_ios.a"
[ -f "$STATICLIB" ] || { echo "error: missing $STATICLIB" >&2; exit 1; }

echo "==> Generating Xcode project"
(
  cd "$ROOT/ios"
  xcodegen generate --spec project.yml
)

APP_BUILD_DIR="$ROOT/target/ios-app/$CONFIGURATION-$SDK"
mkdir -p "$APP_BUILD_DIR"
if [ -n "${RYNTHVX_IOS_DESTINATION:-}" ]; then
  DESTINATION="$RYNTHVX_IOS_DESTINATION"
elif [ "$SDK" = iphonesimulator ]; then
  DESTINATION="generic/platform=iOS Simulator"
else
  DESTINATION="generic/platform=iOS"
fi

echo "==> Building unsigned app ($SDK, $ARCH, $CONFIGURATION)"
xcodebuild \
  -project "$ROOT/ios/RynthVX.xcodeproj" \
  -scheme RynthVX \
  -configuration "$CONFIGURATION" \
  -sdk "$SDK" \
  -destination "$DESTINATION" \
  ARCHS="$ARCH" \
  ONLY_ACTIVE_ARCH=YES \
  CODE_SIGNING_ALLOWED=NO \
  CODE_SIGNING_REQUIRED=NO \
  CONFIGURATION_BUILD_DIR="$APP_BUILD_DIR" \
  RYNTHVX_RUST_LIB_DIR="$LIB_DIR" \
  build

APP_PATH="$APP_BUILD_DIR/RynthVX.app"
[ -d "$APP_PATH" ] || { echo "error: app bundle was not produced at $APP_PATH" >&2; exit 1; }
[ -x "$APP_PATH/RynthVX" ] || { echo "error: app executable missing in $APP_PATH" >&2; exit 1; }
echo "APP_PATH=$APP_PATH"
