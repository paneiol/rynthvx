#!/usr/bin/env bash
# Phase 1 iOS simulator smoke test for RynthVX.
#
# Runs an x86_64-apple-ios build of rynthvx-synth (and optionally a lib test
# binary) inside an Intel iOS Simulator via `xcrun simctl spawn`. Override
# SYNTH_BIN when using an arm64 simulator build on Apple Silicon.
#
# Without a voicebank fixture this checks CLI startup and the identity
# selftest, then reports the render as skipped. With a fixture it imports a
# source context file and a manual identity, verifies context.json persists
# under the iOS sandbox layout, and renders a short phrase to WAV under an
# explicit duration identity, asserting non-silent audio.
#
# Environment:
#   SIM_UDID                     Optional booted/available simulator UDID.
#   SYNTH_BIN                    Path to the simulator rynthvx-synth binary.
#   IDENTITY_TEST_BIN            Optional lib test binary; runs the context
#                                save/verify/load selftest on the simulator.
#   RYNTHVX_FIXTURE_VOICE        Optional path to a voicebank revision dir.
#   RYNTHVX_FIXTURE_ARCHIVE      Optional encrypted fixture archive (openssl
#                                AES-256-CBC PBKDF2, 200000 iterations,
#                                decrypting to a .tar.gz with one voicebank).
#   RYNTHVX_FIXTURE_KEY          Passphrase for RYNTHVX_FIXTURE_ARCHIVE.
#   RYNTHVX_SMOKE_OUT            Output directory (default target/ios-smoke-out).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${RYNTHVX_SMOKE_OUT:-$ROOT/target/ios-smoke-out}"
SYNTH_BIN="${SYNTH_BIN:-$ROOT/target/x86_64-apple-ios/debug/rynthvx-synth}"
IDENTITY_TEST_BIN="${IDENTITY_TEST_BIN:-}"
SMOKE_IDENTITY_HEX="0x1122334455667788"
SECOND_IDENTITY_HEX="0x0f1e2d3c4b5a6978"

fail() {
  echo "error: $*" >&2
  exit 1
}

[ "$(uname -s)" = "Darwin" ] || fail "this smoke test requires macOS with xcrun simctl"
command -v xcrun >/dev/null 2>&1 || fail "xcrun is not available"
command -v python3 >/dev/null 2>&1 || fail "python3 is not available"
[ -f "$SYNTH_BIN" ] || fail "missing simulator binary: $SYNTH_BIN (set SYNTH_BIN)"
SYNTH_BIN="$(cd "$(dirname "$SYNTH_BIN")" && pwd)/$(basename "$SYNTH_BIN")"
chmod +x "$SYNTH_BIN"

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
rm -rf "$OUT_DIR/simhome" "$OUT_DIR/simtmp" "$OUT_DIR/fixture"
mkdir -p "$OUT_DIR/simhome/Library/Application Support" "$OUT_DIR/simtmp"
SIM_HOME="$OUT_DIR/simhome"
SIM_TMP="$OUT_DIR/simtmp"
CONTEXT_PATH="$SIM_HOME/Library/Application Support/RynthV/context.json"

cleanup() {
  # Never leave a decrypted fixture or the test identity context behind for
  # artifact upload.
  rm -rf "$OUT_DIR/fixture" "$OUT_DIR/fixture.tar.gz" "$SIM_HOME" "$SIM_TMP"
}
trap cleanup EXIT

IDENTITY_SELFTEST="synthesis::voice::session_identity::imported::storage::tests::saved_context_round_trip_verifies_open_paths"
SIM_UDID="${SIM_UDID:-}"
if [ -z "$SIM_UDID" ]; then
  SIM_UDID="$(python3 - <<'PY'
import json
import subprocess
import sys


def simctl_json(*args):
    output = subprocess.check_output(["xcrun", "simctl", *args], text=True)
    return json.loads(output)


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

for runtime in sorted(devices):
    if "iOS" not in runtime:
        continue
    for device in devices[runtime]:
        if device.get("isAvailable", True):
            print(device["udid"])
            sys.exit(0)

runtimes = simctl_json("list", "runtimes", "-j")["runtimes"]
runtime = next(
    (r["identifier"] for r in runtimes if r.get("isAvailable", False) and "iOS" in r.get("identifier", "")),
    None,
)
if runtime is None:
    raise SystemExit("no available iOS simulator runtime found")
device_types = simctl_json("list", "devicetypes", "-j")["devicetypes"]
device_type = next(
    (d["identifier"] for d in device_types if "iPhone" in d.get("name", "")),
    None,
)
if device_type is None:
    raise SystemExit("no iOS simulator device type found")
created = subprocess.check_output(
    ["xcrun", "simctl", "create", "RynthVX Smoke", device_type, runtime], text=True
).strip()
print(created)
PY
)"
fi
[ -n "$SIM_UDID" ] || fail "could not select an iOS simulator"
echo "Using iOS Simulator: $SIM_UDID"
xcrun simctl boot "$SIM_UDID" >/dev/null 2>&1 || true
xcrun simctl bootstatus "$SIM_UDID" -b

sim_run() {
  SIMCTL_CHILD_HOME="$SIM_HOME" \
  SIMCTL_CHILD_CFFIXED_USER_HOME="$SIM_HOME" \
  SIMCTL_CHILD_TMPDIR="$SIM_TMP" \
  xcrun simctl spawn "$SIM_UDID" "$@"
}

run_sim_logged() {
  local log="$1"
  shift
  {
    printf '+ simctl spawn %s\n' "$*"
  } >"$log"
  if ! sim_run "$@" 2>&1 | tee -a "$log"; then
    fail "command failed on simulator: $* (log: $log)"
  fi
}

echo "==> CLI help on iOS Simulator"
run_sim_logged "$OUT_DIR/help.log" "$SYNTH_BIN" --help
grep -q "RynthVX synthesis tools" "$OUT_DIR/help.log" || fail "unexpected --help output"

SELFTEST_STATUS="skipped"
if [ -n "$IDENTITY_TEST_BIN" ]; then
  [ -f "$IDENTITY_TEST_BIN" ] || fail "missing IDENTITY_TEST_BIN: $IDENTITY_TEST_BIN"
  IDENTITY_TEST_BIN="$(cd "$(dirname "$IDENTITY_TEST_BIN")" && pwd)/$(basename "$IDENTITY_TEST_BIN")"
  chmod +x "$IDENTITY_TEST_BIN"
  echo "==> Identity context selftest on iOS Simulator"
  run_sim_logged "$OUT_DIR/identity-selftest.log" \
    "$IDENTITY_TEST_BIN" "$IDENTITY_SELFTEST" --exact --nocapture
  grep -Eq '1 passed' "$OUT_DIR/identity-selftest.log" \
    || fail "identity selftest did not report 1 passed"
  SELFTEST_STATUS="passed"
else
  echo "::notice::IDENTITY_TEST_BIN not set; skipping simulator identity selftest."
fi

VOICE_DIR="${RYNTHVX_FIXTURE_VOICE:-}"
if [ -z "$VOICE_DIR" ] && [ -n "${RYNTHVX_FIXTURE_ARCHIVE:-}" ]; then
  [ -n "${RYNTHVX_FIXTURE_KEY:-}" ] || fail "RYNTHVX_FIXTURE_KEY is required with RYNTHVX_FIXTURE_ARCHIVE"
  echo "==> Decrypting voicebank fixture archive"
  mkdir -p "$OUT_DIR/fixture"
  openssl enc -d -aes-256-cbc -pbkdf2 -iter 200000 \
    -in "$RYNTHVX_FIXTURE_ARCHIVE" \
    -out "$OUT_DIR/fixture.tar.gz" \
    -pass env:RYNTHVX_FIXTURE_KEY
  tar -xzf "$OUT_DIR/fixture.tar.gz" -C "$OUT_DIR/fixture"
  VOICE_DIR="$(python3 - "$OUT_DIR/fixture" <<'PY'
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
directories = sorted({path.parent for path in root.rglob("*.dnni")})
if not directories:
    raise SystemExit("fixture archive contains no .dnni voicebank directory")
print(directories[0])
PY
)"
fi

write_skipped_summary() {
  local reason="$1"
  python3 - "$OUT_DIR/smoke-summary.json" "$SIM_UDID" "$SELFTEST_STATUS" "$reason" <<'PY'
import json
import sys
import time

path, udid, selftest, reason = sys.argv[1:5]
summary = {
    "schema": 1,
    "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    "simulator_udid": udid,
    "help": "passed",
    "identity_selftest": selftest,
    "fixture": None,
    "import_context_file": None,
    "import_manual_identity": None,
    "render": {"status": "skipped", "reason": reason},
}
with open(path, "w", encoding="utf-8", newline="\n") as handle:
    json.dump(summary, handle, indent=2)
    handle.write("\n")
print(json.dumps(summary, indent=2))
PY
}

if [ -z "$VOICE_DIR" ]; then
  echo "::notice::No voicebank fixture supplied (RYNTHVX_FIXTURE_VOICE or RYNTHVX_FIXTURE_ARCHIVE); simulator render SKIPPED."
  write_skipped_summary "no voicebank fixture supplied"
  exit 0
fi

[ -d "$VOICE_DIR" ] || fail "voicebank fixture directory not found: $VOICE_DIR"
VOICE_DIR="$(cd "$VOICE_DIR" && pwd)"

echo "==> Inspect voicebank on iOS Simulator"
run_sim_logged "$OUT_DIR/inspect.log" \
  "$SYNTH_BIN" inspect-voice --voice "$VOICE_DIR" --output "$OUT_DIR/inspect.json"
eval "$(python3 - "$OUT_DIR/inspect.json" <<'PY'
import json
import shlex
import sys

report = json.load(open(sys.argv[1], encoding="utf-8-sig"))
configuration = report["voice"]["configuration"]
languages = configuration.get("supported_languages") or []
print("VOICE_NAME=" + shlex.quote(str(configuration["name"])))
print("MODEL_VERSION=" + str(int(configuration["model_version"])))
print("VOICE_FAMILY=" + shlex.quote(str(configuration["family"])))
print("HAS_ENGLISH=" + ("1" if "english-arpabet" in languages else "0"))
PY
)"
echo "Fixture: $VOICE_NAME ($VOICE_FAMILY, model version $MODEL_VERSION)"
case "$VOICE_FAMILY" in
  Sv2|Sv2Compatible) ;;
  *) fail "fixture must be an SV2 or SV2-compatible voice requiring a model identity (got $VOICE_FAMILY)" ;;
esac
[ "$HAS_ENGLISH" = "1" ] || fail "fixture must support english-arpabet for the smoke phrase"

python3 - "$OUT_DIR/source-context.json" "$OUT_DIR/score.json" \
  "$VOICE_NAME" "$MODEL_VERSION" "$SMOKE_IDENTITY_HEX" <<'PY'
import json
import sys

context_path, score_path, name, version, identity_hex = sys.argv[1:6]
identity = int(identity_hex, 16)
context = {
    "voices": [
        {
            "voiceName": name,
            "modelVersion": int(version),
            "identity": identity,
        }
    ]
}
with open(context_path, "w", encoding="utf-8", newline="\n") as handle:
    json.dump(context, handle, indent=2)
    handle.write("\n")
score = {
    "start_seconds": 0.0,
    "visible_begin_seconds": 0.0,
    "notes": [
        {
            "duration_seconds": 1.0,
            "pitch": 60.0,
            "phones": [
                {"language": "english-arpabet", "token": token}
                for token in ("ah", "l", "ow")
            ],
        }
    ],
}
with open(score_path, "w", encoding="utf-8", newline="\n") as handle:
    json.dump(score, handle, indent=2)
    handle.write("\n")
PY

verify_context() {
  local report_path="$1"
  local expected_identity_hex="$2"
  local expected_path="$3"
  python3 - "$report_path" "$CONTEXT_PATH" "$VOICE_NAME" "$MODEL_VERSION" "$expected_identity_hex" "$expected_path" <<'PY'
import json
import os
import sys

report_path, context_path, name, version, expected_hex, expected_report_path = sys.argv[1:7]
expected_identity = int(expected_hex, 16)
report = json.load(open(report_path, encoding="utf-8-sig"))
assert report.get("imported") is True, report
assert report.get("voice_name") == name, report
assert int(report.get("model_version")) == int(version), report
assert os.path.abspath(report.get("context_path", "")) == os.path.abspath(expected_report_path), (
    report.get("context_path"),
    expected_report_path,
)
assert os.path.isfile(context_path), context_path
context = json.load(open(context_path, encoding="utf-8-sig"))
voices = context.get("voices", [])
matches = [
    voice
    for voice in voices
    if voice.get("voiceName") == name and int(voice.get("modelVersion", -1)) == int(version)
]
assert len(voices) == 1, voices
assert len(matches) == 1, matches
assert int(matches[0]["identity"]) == expected_identity, (matches[0], expected_hex)
print(f"context.json verified: {name} model {version} identity 0x{expected_identity:016x}")
PY
}

echo "==> Import context file on iOS Simulator"
run_sim_logged "$OUT_DIR/import-context-file.log" \
  "$SYNTH_BIN" import-context --voice "$VOICE_DIR" \
  --context-file "$OUT_DIR/source-context.json" \
  --output "$OUT_DIR/import-context-file.json"
verify_context "$OUT_DIR/import-context-file.json" "$SMOKE_IDENTITY_HEX" "$CONTEXT_PATH" | tee "$OUT_DIR/verify-context-file.log"

echo "==> Import manual identity on iOS Simulator"
run_sim_logged "$OUT_DIR/import-manual.log" \
  "$SYNTH_BIN" import-context --voice "$VOICE_DIR" \
  --identity "$SECOND_IDENTITY_HEX" \
  --output "$OUT_DIR/import-manual.json"
verify_context "$OUT_DIR/import-manual.json" "$SECOND_IDENTITY_HEX" "$CONTEXT_PATH" | tee "$OUT_DIR/verify-manual.log"

echo "==> Re-import context file (restores smoke identity)"
run_sim_logged "$OUT_DIR/import-context-restore.log" \
  "$SYNTH_BIN" import-context --voice "$VOICE_DIR" \
  --context-file "$OUT_DIR/source-context.json" \
  --output "$OUT_DIR/import-context-restore.json"
verify_context "$OUT_DIR/import-context-restore.json" "$SMOKE_IDENTITY_HEX" "$CONTEXT_PATH" | tee "$OUT_DIR/verify-restore.log"

echo "==> Render smoke phrase on iOS Simulator (debug build; this can take minutes)"
run_sim_logged "$OUT_DIR/render.log" \
  "$SYNTH_BIN" render-score --voice "$VOICE_DIR" \
  --input "$OUT_DIR/score.json" \
  --wav "$OUT_DIR/smoke.wav" \
  --output "$OUT_DIR/render-report.json" \
  --duration-identity "$SMOKE_IDENTITY_HEX"

python3 - "$OUT_DIR/render-report.json" "$OUT_DIR/smoke.wav" "$SMOKE_IDENTITY_HEX" <<'PY'
import hashlib
import json
import math
import struct
import sys

report_path, wav_path, expected_hex = sys.argv[1:4]
report = json.load(open(report_path, encoding="utf-8-sig"))
assert report.get("audio_generated") is True, report.get("audio_generated")
audio = report.get("audio")
assert isinstance(audio, dict), audio
assert int(audio["sample_rate"]) == 48000, audio["sample_rate"]
assert int(audio["channels"]) == 1, audio["channels"]
assert int(audio["frames"]) > 0, audio["frames"]
assert float(audio["rms"]) > 1e-4, audio["rms"]
assert float(audio["peak"]) > 1e-3, audio["peak"]
assert str(audio.get("duration_identity_hex", "")).lower() == expected_hex.lower(), audio
assert audio.get("identity_source") == "explicit invocation override", audio.get("identity_source")

data = open(wav_path, "rb").read()
assert data[:4] == b"RIFF" and data[8:12] == b"WAVE", "not a RIFF/WAVE file"
position = 12
pcm = None
while position + 8 <= len(data):
    chunk_id = data[position : position + 4]
    chunk_size = struct.unpack_from("<I", data, position + 4)[0]
    payload = data[position + 8 : position + 8 + chunk_size]
    if chunk_id == b"data":
        pcm = payload
        break
    position += 8 + chunk_size + (chunk_size % 2)
assert pcm is not None and len(pcm) == int(audio["frames"]) * 4, (len(pcm) if pcm else None, audio["frames"])
samples = [sample[0] for sample in struct.iter_unpack("<f", pcm)]
assert samples and all(math.isfinite(sample) for sample in samples), "non-finite audio samples"
rms = math.sqrt(sum(sample * sample for sample in samples) / len(samples))
peak = max(abs(sample) for sample in samples)
assert rms > 1e-4, f"WAV RMS too low: {rms}"
assert peak > 1e-3, f"WAV peak too low: {peak}"
print(
    "WAV verified: "
    f"frames={len(samples)} rms={rms:.6f} peak={peak:.6f} "
    f"bytes={len(data)} sha256={hashlib.sha256(data).hexdigest()}"
)
PY

python3 - "$OUT_DIR/smoke-summary.json" "$OUT_DIR" "$SIM_UDID" "$SELFTEST_STATUS" \
  "$SMOKE_IDENTITY_HEX" "$SECOND_IDENTITY_HEX" <<'PY' | tee "$OUT_DIR/summary.log"
import hashlib
import json
import os
import sys
import time

summary_path, out_dir, udid, selftest, identity_hex, second_hex = sys.argv[1:7]


def load(name):
    return json.load(open(os.path.join(out_dir, name), encoding="utf-8-sig"))


inspect = load("inspect.json")
configuration = inspect["voice"]["configuration"]
report = load("render-report.json")
audio = report["audio"]
wav_path = os.path.join(out_dir, "smoke.wav")
summary = {
    "schema": 1,
    "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    "simulator_udid": udid,
    "help": "passed",
    "identity_selftest": selftest,
    "fixture": {
        "voice_name": configuration["name"],
        "model_version": configuration["model_version"],
        "family": configuration["family"],
    },
    "import_context_file": {
        "passed": True,
        "identity": identity_hex,
        "context_path": load("import-context-restore.json")["context_path"],
    },
    "import_manual_identity": {
        "passed": True,
        "identity": second_hex,
        "context_path": load("import-manual.json")["context_path"],
    },
    "render": {
        "status": "passed",
        "duration_identity_hex": audio["duration_identity_hex"],
        "identity_source": audio["identity_source"],
        "sample_rate": audio["sample_rate"],
        "channels": audio["channels"],
        "frames": audio["frames"],
        "duration_seconds": audio["duration_seconds"],
        "rms": audio["rms"],
        "peak": audio["peak"],
        "render_ms": audio["render_ms"],
        "wav_bytes": os.path.getsize(wav_path),
        "wav_sha256": hashlib.sha256(open(wav_path, "rb").read()).hexdigest(),
    },
}
with open(summary_path, "w", encoding="utf-8", newline="\n") as handle:
    json.dump(summary, handle, indent=2)
    handle.write("\n")
print(json.dumps(summary, indent=2))
PY

echo "Phase 1 iOS simulator smoke test PASSED"
