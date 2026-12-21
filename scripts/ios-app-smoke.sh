#!/usr/bin/env bash
# Install, launch and photograph the unsigned RynthVX iOS Simulator app.
# Verifies that the process stays alive and saves a screenshot plus unified
# logs for visual inspection. No signing credentials are used.
#
# Environment:
#   APP_PATH       Default target/ios-app/Debug-iphonesimulator/RynthVX.app
#   SIM_UDID       Optional simulator UDID (selected/created when omitted)
#   RYNTHVX_IOS_APP_SMOKE_OUT  Default target/ios-app-smoke
#   STARTUP_WAIT   Seconds before checking the launched process (default 12)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_PATH="${APP_PATH:-$ROOT/target/ios-app/Debug-iphonesimulator/RynthVX.app}"
OUT_DIR="${RYNTHVX_IOS_APP_SMOKE_OUT:-$ROOT/target/ios-app-smoke}"
STARTUP_WAIT="${STARTUP_WAIT:-12}"
SIM_UDID="${SIM_UDID:-}"

fail() {
  echo "error: $*" >&2
  exit 1
}

[ "$(uname -s)" = Darwin ] || fail "this smoke test requires macOS"
command -v xcrun >/dev/null 2>&1 || fail "xcrun is unavailable"
[ -d "$APP_PATH" ] || fail "app bundle not found: $APP_PATH"
APP_PATH="$(cd "$APP_PATH" && pwd)"
mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

if [ -z "$SIM_UDID" ]; then
  SIM_UDID="$(python3 - <<'PY'
import json
import subprocess
import sys


def simctl_json(*args):
    return json.loads(subprocess.check_output(["xcrun", "simctl", *args], text=True))


devices = simctl_json("list", "devices", "available", "-j")["devices"]
for runtime, entries in devices.items():
    if "iOS" not in runtime:
        continue
    for device in entries:
        if device.get("isAvailable", True) and device.get("state") == "Booted":
            print(device["udid"])
            sys.exit(0)
for runtime in sorted(devices):
    if "iOS" not in runtime:
        continue
    for device in devices[runtime]:
        if device.get("isAvailable", True) and "iPhone" in device.get("name", ""):
            print(device["udid"])
            sys.exit(0)
runtimes = simctl_json("list", "runtimes", "-j")["runtimes"]
runtime = next(
    (r["identifier"] for r in runtimes if r.get("isAvailable", False) and "iOS" in r.get("identifier", "")),
    None,
)
if runtime is None:
    raise SystemExit("no available iOS simulator runtime")
device_types = simctl_json("list", "devicetypes", "-j")["devicetypes"]
device_type = next((d["identifier"] for d in device_types if "iPhone" in d.get("name", "")), None)
if device_type is None:
    raise SystemExit("no iPhone simulator device type")
print(subprocess.check_output(
    ["xcrun", "simctl", "create", "RynthVX App Smoke", device_type, runtime], text=True
).strip())
PY
)"
fi
[ -n "$SIM_UDID" ] || fail "could not select a simulator"

CONSOLE_JOB=""
collect_logs() {
  if [ -n "${SIM_UDID:-}" ]; then
    xcrun simctl spawn "$SIM_UDID" log show --last 10m --style compact \
      --predicate 'process CONTAINS "RynthVX" OR eventMessage CONTAINS "RynthVX"' \
      >"$OUT_DIR/app-unified.log" 2>&1 || true
    # Preserve any panic crash log from the app container.
    local container=""
    container="$(xcrun simctl get_app_container "$SIM_UDID" "${BUNDLE_ID:-}" data 2>/dev/null || true)"
    if [ -n "$container" ]; then
      local candidate=""
      for candidate in \
        "$container/Library/Application Support/RynthV/crash.log" \
        "$container/Library/Application Support/RynthVX/crash.log"; do
        if [ -f "$candidate" ]; then
          cp "$candidate" "$OUT_DIR/crash.log" || true
          break
        fi
      done
    fi
  fi
}
cleanup() {
  if [ -n "$CONSOLE_JOB" ]; then
    kill "$CONSOLE_JOB" 2>/dev/null || true
    wait "$CONSOLE_JOB" 2>/dev/null || true
    CONSOLE_JOB=""
  fi
  collect_logs
}
trap cleanup EXIT

echo "Using iOS Simulator: $SIM_UDID"
xcrun simctl boot "$SIM_UDID" >/dev/null 2>&1 || true
xcrun simctl bootstatus "$SIM_UDID" -b

BUNDLE_ID="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP_PATH/Info.plist")"
[ -n "$BUNDLE_ID" ] || fail "CFBundleIdentifier is missing"
echo "==> Installing $APP_PATH ($BUNDLE_ID)"
xcrun simctl install "$SIM_UDID" "$APP_PATH" | tee "$OUT_DIR/install.log"

echo "==> Launching $BUNDLE_ID (console captured to console.log)"
# --console streams the app's stdout/stderr (where our logger writes) for
# the lifetime of the process; run it in the background and parse the PID
# from its first line as it appears.
xcrun simctl launch --console "$SIM_UDID" "$BUNDLE_ID" >"$OUT_DIR/console.log" 2>&1 &
CONSOLE_JOB=$!
PID=""
for _ in $(seq 1 40); do
  # `simctl launch --console` buffers its "bundle: pid" line when stdout is
  # redirected to a file (it only flushes when the app exits, which is
  # exactly when we no longer need it), so ask launchd for the PID instead.
  # awk must read to EOF: exiting on the first match would close the pipe
  # while launchctl is still writing, and SIGPIPE would fail the step under
  # `set -o pipefail` (exit 141).
  PID="$(xcrun simctl spawn "$SIM_UDID" launchctl list 2>/dev/null \
    | awk -v b="$BUNDLE_ID" '$1 ~ /^[0-9]+$/ && index($0, b) {if (!found) print $1; found = 1}')"
  if [ -z "$PID" ] && [ -s "$OUT_DIR/console.log" ]; then
    # `head -1` would close the pipe early and make sed die with SIGPIPE,
    # failing the whole step under `set -o pipefail`. awk reads to EOF instead.
    PID="$(sed -nE 's/^.*: ([0-9]+)[[:space:]]*$/\1/p' "$OUT_DIR/console.log" | awk 'NR==1{print}')"
  fi
  [ -n "$PID" ] && break
  kill -0 "$CONSOLE_JOB" 2>/dev/null || break
  sleep 0.5
done
printf '%s\n' "pid=$PID" | tee "$OUT_DIR/launch.log"
if [ -z "$PID" ]; then
  cat "$OUT_DIR/console.log" || true
  fail "could not parse launched PID from simctl console output"
fi
echo "Launched PID: $PID"

sleep "$STARTUP_WAIT"
echo "==> Checking process $PID after ${STARTUP_WAIT}s"
# `launchctl procinfo` exits 0 even for a dead PID and prints the failure
# to its output, so check the output text, not just the exit status.
xcrun simctl spawn "$SIM_UDID" launchctl procinfo "$PID" >"$OUT_DIR/procinfo.log" 2>&1 || true
cat "$OUT_DIR/procinfo.log"
if grep -q "No such process" "$OUT_DIR/procinfo.log" \
  || grep -q "not managed by launchd" "$OUT_DIR/procinfo.log" \
  || grep -q "could not resolve path" "$OUT_DIR/procinfo.log"; then
  fail "app exited or crashed during startup (PID $PID is gone)"
fi
if ! grep -Eq "pid = $PID|pid => $PID" "$OUT_DIR/procinfo.log" && ! grep -q "$PID" "$OUT_DIR/procinfo.log"; then
  fail "procinfo output does not show launched PID $PID"
fi

echo "==> Capturing screenshot"
xcrun simctl io "$SIM_UDID" screenshot "$OUT_DIR/app.png"
python3 - "$OUT_DIR/app.png" <<'PY'
import os
import struct
import sys

path = sys.argv[1]
data = open(path, "rb").read(24)
assert data[:8] == b"\x89PNG\r\n\x1a\n", "screenshot is not a PNG"
width, height = struct.unpack(">II", data[16:24])
assert width > 0 and height > 0, (width, height)
size = os.path.getsize(path)
assert size > 1000, size
print(f"screenshot: {width}x{height}, {size} bytes")
PY

collect_logs
xcrun simctl terminate "$SIM_UDID" "$BUNDLE_ID" >"$OUT_DIR/terminate.log" 2>&1 || true

# Headless Phase 3 probe: relaunch the same app with RYNTHVX_IOS_AUDIO_PROBE=1
# (passed through simctl's SIMCTL_CHILD_ prefix). It configures the
# AVAudioSession, opens the CoreAudio output stream and counts frames
# rendered, and creates a CoreMIDI client, then exits on its own.
echo "==> Running audio/MIDI probe (CoreAudio output + CoreMIDI client)"
PROBE_LOG="$OUT_DIR/audio-probe.log"
SIMCTL_CHILD_RYNTHVX_IOS_AUDIO_PROBE=1 \
  xcrun simctl launch --console "$SIM_UDID" "$BUNDLE_ID" >"$PROBE_LOG" 2>&1 &
PROBE_JOB=$!
PROBE_WAITED=0
while kill -0 "$PROBE_JOB" 2>/dev/null && [ "$PROBE_WAITED" -lt 60 ]; do
  sleep 0.5
  PROBE_WAITED=$((PROBE_WAITED + 1))
done
if kill -0 "$PROBE_JOB" 2>/dev/null; then
  echo "audio/MIDI probe timed out; terminating"
  xcrun simctl terminate "$SIM_UDID" "$BUNDLE_ID" >/dev/null 2>&1 || true
fi
wait "$PROBE_JOB" 2>/dev/null || true
cat "$PROBE_LOG" || true
AUDIO_PROBE="failed"
if grep -q '\[rynthvx-ios-probe\] result=PASS' "$PROBE_LOG"; then
  AUDIO_PROBE="passed"
else
  # Informational for now: CI simulators may lack a usable audio device.
  # The result is recorded in summary.json and the full log is uploaded.
  echo "::warning::audio/MIDI probe did not pass (see audio-probe.log)"
fi
echo "Audio/MIDI probe: $AUDIO_PROBE"

python3 - "$OUT_DIR/summary.json" "$SIM_UDID" "$APP_PATH" "$BUNDLE_ID" "$PID" "$OUT_DIR/app.png" "$AUDIO_PROBE" <<'PY'
import json
import os
import sys
import time

path, udid, app, bundle_id, pid, screenshot, audio_probe = sys.argv[1:8]
summary = {
    "schema": 1,
    "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    "simulator_udid": udid,
    "app_path": app,
    "bundle_id": bundle_id,
    "launched_pid": int(pid),
    "process_alive_after_startup": True,
    "screenshot_bytes": os.path.getsize(screenshot),
    "audio_midi_probe": audio_probe,
    "status": "passed",
}
with open(path, "w", encoding="utf-8", newline="\n") as handle:
    json.dump(summary, handle, indent=2)
    handle.write("\n")
print(json.dumps(summary, indent=2))
PY

echo "Phase 2 iOS app shell smoke PASSED"
