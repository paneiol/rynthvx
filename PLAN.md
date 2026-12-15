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
| Phase 0 `cargo check` green for both iOS targets | **~85%** | Every failure so far is mechanical: desktop-only crates (`rfd`, `trash`, `arboard`, `midir`) and SDK-unavailable C calls (Lua `system()`). No architectural dead end hit yet. |
| Bootable native shell (egui UI interactive in simulator + device) | **~60–70%** | eframe 0.36 has no turnkey iOS runner. winit's UIKit backend + egui-winit + wgpu/Metal is the fallback, but wiring touch, lifecycle, and safe areas is real work. |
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
- Latest run (**49559774077**, `2298b46`) failed in step 7 as expected; device
  step skipped:
  1. `trash` 5.4.0 has no iOS platform module (`platform::PlatformTrashContext`
     unresolved).
  2. Vendored Lua (`native/scripts/lua/loslib.c`) fails because iOS marks
     `system()` unavailable; reached via `native/scripts/build.rs`.
- Already fixed: `rfd` is target-gated off iOS and all dialog call sites go
  through `src/dialogs.rs` (cancelled-result stubs on iOS).

### Phase 0 fix queue (in order)

1. **`trash`** — only one call site (`src/ui/product_removal.rs:144`:
   `trash::delete_all`). Add a small shim like `dialogs.rs`; on iOS remove
   directly or return "not supported". Gate the crate dependency off iOS.
2. **Lua on iOS** — patch the vendored Lua config/source used by
   `native/scripts/build.rs` for iOS: `os.execute` must not call `system()`;
   check `popen`/`dlopen`/`setenv` paths too (define an iOS branch instead of
   `LUA_USE_MACOSX` or stub `l_system`).
3. **`arboard`** — only two call sites (`src/ui/scripts/actions.rs:57–58` in
   `clipboard.get` / `clipboard.set`). Route through a clipboard shim stub on
   iOS; implement `UIPasteboard` later.
4. **`midir`** — only three references (`src/synthesis/runtime/playback/midi.rs`).
   Gate MIDI input off iOS for v1 (add CoreMIDI later if needed).
5. **R1 renderer static linking** — `native/build.rs` currently emits a
   `.dylib` and `src/synthesis/r1_std/pipeline/renderer.rs` `dlopen`s it. On iOS
   build a static `.a`, link it with `cargo:rustc-link-lib=static=...`, and call
   the `extern "C"` symbols directly (no `dlopen`).
6. **Platform paths** — `src/platform.rs`: add `target_os = "ios"` branches.
   Use app-sandbox paths (`HOME/Documents` for shared voicebank/instrument
   folders, `HOME/Library/Application Support` for config) and stub
   `open_in_file_manager` (or open via UIKit later).
7. **Crate feature/target checks** — verify `eframe`/`winit`/`wgpu`/`cpal`
   compile for `aarch64-apple-ios`: wgpu needs the `metal` feature on iOS (the
   `macos` cfg block doesn't apply to iOS), and `accesskit`/winit desktop
   assumptions may need gating. Build scripts must keep host-vs-target logic
   straight.
8. **Device target** — run the `aarch64-apple-ios` library check (skipped while
   simulator fails).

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
