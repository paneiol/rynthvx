# RynthVX iOS Port — PLAN

Native on-device iOS app (Rust staticlib + thin Swift/ObjC Xcode shell), **no**
emulation, streaming, or web wrapper. Unpublished, GitHub-only distribution: no
Apple signing, no App Store/TestFlight. CI on free macOS runners produces
artifacts; installing on a real iPhone/iPad is done by the user via sideloading
tools (AltStore/SideStore) that re-sign with a personal Apple ID.

Detailed feasibility notes live in [`docs/IOS_PORT_PLAN.md`](docs/IOS_PORT_PLAN.md).

## Odds (honest estimates, 2026-12-15)

These are subjective engineering estimates, not measured numbers:

| Outcome | Odds | Main reason |
|---|---|---|
| Phase 0 `cargo check` green for both iOS targets | **~90%** | Simulator check (lib, tests, main binary) is already green; device check pending. Every failure so far was mechanical: desktop-only crates (`rfd`, `trash`, `arboard`, `midir`), Lua `system()`, and iOS cfg assumptions. |
| Bootable native shell (egui UI interactive in simulator + device) | **~65–75%** | eframe 0.36 has explicit iOS cfg/runner paths and compiles clean for iOS targets, but getting a real app bundle running with touch, lifecycle, and safe areas is still unproven. Fallback is the egui-winit + wgpu/Metal runner. |
| Audio playback + WAV export on device | **~55–65%** | `cpal` 0.18 has an iOS CoreAudio backend; `AVAudioSession` category/interruption/background-audio glue and real-device testing are still needed. |
| Real voicebanks render (with context-file / manual identity import) | **~70–80%** | The cross-platform path already exists: `import_context_file` / `save_manual_identity` and the DUR key override are platform-independent. Rendering is pure Rust + portable C + wasmi. |
| Automatic SynthV *session* import on iOS | **~35–50%** | Automatic session decode is Windows‑x64-only (SMBIOS + Blowfish). On iOS this likely stays "import a `context.json` or enter the identity/key" unless a separate identity strategy is built. Not required to render voicebanks. |
| Usable, sideloadable app you'd actually use (touch UX, import, ARM perf) | **~35–50%** | Touch piano-roll ergonomics, document picker, ARM/memory/thermal tuning, and the long tail of desktop assumptions. |

**Overall:** feasible, nothing fundamental has blocked it yet, but the odds of a
polished usable app depend mostly on UI/shell effort and real-device testing,
not on the synth core. Do Phase 1 + Phase 2 as early go/no-go gates before
investing in polish.

## Current status

- Branch: `feat/ios-ci-spike` (from upstream `ada2679`, independent of desktop
  fixes on `fix/instrument-rev101-vocabulary`).
- Phase 0 CI workflow: `.github/workflows/ios.yml` on `macos-26-intel`
  (14 GB Intel pool; Xcode 27 is not installed there, it selects newest,
  currently 26.6). `xcode-27` arm64 pool was left queued unassigned by GitHub.
- Free alternative: `codemagic.yaml` (500 Mac mini M2 min/month, Xcode 27.0).
- Run **49565434792** (`972cdb6`): simulator check for `--lib --tests --bin
  rynthvx` **passed**; the `aarch64-apple-ios` device library check is the
  remaining step.
- Fixed in this round:
  1. `rfd` target-gated off iOS; dialog call sites routed through
     `src/dialogs.rs` (cancelled-result stubs on iOS).
  2. `trash` shim (`src/trash.rs`: confirmed product removal deletes directly
     on iOS) and crate gated off iOS.
  3. `arboard` shim (`src/os_clipboard.rs`, used by script clipboard actions)
     and crate gated off iOS. Note: eframe → egui-winit still pulls `arboard`
     on iOS for its `clipboard` feature, but it compiles.
  4. MIDI input gated off iOS (`ports()` returns empty, `connect()` errors);
     `midir` dependency gated off iOS.
  5. Vendored Lua compiled with `LUA_USE_IOS` (already supported by the
     vendored `luaconf.h`/`loslib.c`, stubs `system()`).
  6. R1 renderer built as static `libr1_llsm2.a` and linked on iOS;
     `renderer.rs` calls `r1_llsm2_*` symbols directly instead of `dlopen`.
     R1 STD resource resolution on iOS skips the dylib probe and uses the app
     executable as the renderer identity.
  7. `platform.rs`: iOS `config_root` under container
     `Library/Application Support`; `open_in_file_manager` returns unsupported.
  8. `wgpu` metal feature enabled for the iOS target.

### Phase 0 remaining

1. Confirm the device-target library check passes (currently running / re-check
   logs for run **49565434792**).
2. Update PLAN.md status and close Phase 0.
3. Start Phase 1: get a real synthesis run executing on an Apple target
   (arm64 simulator or device; Intel GitHub runners cannot execute
   `aarch64-apple-ios-sim` binaries, so this likely uses Codemagic M2 or a
   sideloaded device build).

## Phases

| Phase | Deliverable | Done when / gate |
|---|---|---|
| **0. CI compile spike** | `cargo check` for `aarch64-apple-ios-sim` and `aarch64-apple-ios` green; desktop-only deps shimmed/gated | Both checks pass and upload logs. No signing involved. |
| **1. Identity & render smoke spike** | Headless test/tool: load a test voicebank from a fixture directory with a context-file / manual identity, run the duration stage and render a short phrase to WAV; verify on an Apple target | Produces non-silent audio. **Go/no-go:** confirms the core works under an iOS-style identity. Automatic session import stays optional. |
| **2. Bootable shell** | Xcode project (Swift/ObjC `UIApplicationMain`, Rust staticlib) with UIKit window, egui-winit + wgpu/Metal rendering; build with `CODE_SIGNING_ALLOWED=NO` for simulator, artifact uploaded | UI is interactive in the iOS Simulator. Fallback if eframe can't be reused: thin winit/egui-winit/wgpu runner. |
| **3. Audio** | `cpal` CoreAudio output, `AVAudioSession` category/interruptions/sample-rate glue, background audio (`UIBackgroundModes`), playback + WAV export | A project makes sound on a real device and exports a WAV. |
| **4. Data & import UX** | Sandbox layout `Documents/Voicebanks/` and `Documents/Instruments/`, Files app visibility (`UIFileSharingEnabled`), document-picker import (`UIDocumentPickerViewController`), pasteboard, context identity import; bundled phoneme/support resources | A real voicebank loads from `Documents/Voicebanks` and renders on device. |
| **5. Parity & polish** | Touch piano-roll ergonomics, gestures, safe-area/insets, ARM performance/memory/thermal tuning, file-size trimming | Build is usable day-to-day on the user's device. |
| **6. Distribution** | CI produces unsigned simulator/device build artifacts + GitHub Release packaging; sideload instructions (AltStore/SideStore re-sign with personal Apple ID) | Someone else can install from a Release asset. No signing secrets in CI. |

## Bundled resources — provenance caveat

The app needs phoneme tables (`phoneme-table.tsv`, `*-phones.txt`, `clf-data`/
`clf-data2` dictionaries), duration models (`duration_*.dnni`), and
`instrument_controller.wasm`. On desktop these come from the user's own
Synthesizer V installation. Committing Dreamtonics data into a public repo
would redistribute their assets, so: ship only what can legitimately be
bundled, and attach the rest as GitHub Release assets supplied by the
maintainer from their own installation (same as the desktop release bundle).
Minimal rendering tables are small; full dictionaries (tens of MB) are only
needed for lyric conversion features. Voicebanks and instruments are never
bundled (100 MB+ each) — users copy them into `Documents/Voicebanks/` and
`Documents/Instruments/`.

## Risks & mitigations

| Risk | Impact | Mitigation / fallback |
|---|---|---|
| eframe 0.36 can't compile/run on iOS | High if it blocks shell | Gate desktop-only app code; build shell on egui-winit + wgpu directly (known community pattern for egui on iOS). |
| R1 renderer `dlopen` → static + symbol wiring | Medium | Straightforward build.rs change; call exported `r1_llsm2_*` symbols via `extern "C"`. |
| Touch UX on a mouse-first piano roll | High effort, not technical blocker | Reuse egui input; add touch-specific gestures/zoom; iterate on device via sideload. |
| ARM/device performance & memory limits (Jetsam) | Medium | Benchmark on device in Phase 5; wasmi is portable interpreter; R1 C is plain C11 with SSE disabled, portable but unoptimized for ARM — profile early. |
| Automatic SynthV session import on iOS | Low for core rendering, medium for UX | Context-file/manual identity import already exists; provide a way to generate `context.json` on desktop/from key. |
| GitHub macOS runner capacity / Xcode version | Medium for iteration speed | `macos-26-intel` is usable today (Xcode 26.6); fallback Codemagic (free 500 min/month, Xcode 27.0). |
| Real-device testing impossible in CI | Medium | Simulator checks in CI; device tests are sideloaded builds from CI artifacts, re-signed by the user on their device. |
| Free Apple ID provisioning expires (7 days) | Low/medium for use | Expected with sideloading (AltStore/SideStore refreshes); paid developer account not required for personal use. |

## Out of scope for v1

- VST3 / ARA plugins (no desktop plugin formats on iOS; AUv3 is a separate
  later project).
- Desktop install auto-detection and SynthV process scanning.
- OS file associations beyond Info.plist document types.
- App Store / TestFlight / notarization.

## v1 definition of done

- CI on a free macOS runner produces installable artifacts without any signing
  credentials.
- App runs natively on-device (UIKit + Metal), manages `Documents/Voicebanks`
  and `Documents/Instruments`, imports support resources, plays back and exports
  a project with a real voicebank.
- Sideloading instructions are documented and verified on a physical device.
