# Native iOS port — plan & feasibility

Status: Phase 0 (CI compile spike) started on `feat/ios-ci-spike`.
Distribution model: **unpublished, GitHub-only**. No Apple signing,
no App Store/TestFlight. Builds are produced by GitHub Actions macOS
runners and distributed as artifacts/GitHub Release assets; on a real
device they are sideloaded with a free provisioning identity via
tools such as AltStore/SideStore (which re-sign locally).

## Decisions

- Native on-device iOS app (Rust staticlib + thin Xcode/Swift shell),
  **not** emulation, streaming, or a web wrapper.
- Xcode 27 on the CI runner where available (workflow selects the
  newest installed Xcode, preferring `Xcode_27*.app`).
- User data layout inside the app sandbox, visible via Files
  (`UIFileSharingEnabled`):
  - `Documents/Voicebanks/`
  - `Documents/Instruments/`
  - additional app folders (projects, phoneme data) alongside them.
- Phoneme data and other small support resources bundled in the app
  or as Release assets (see "Bundled resources" below). Voicebanks
  and instruments themselves are **not** bundled (100 MB+ each) —
  users copy them into the Documents folders above.

## Bundled resources — provenance caveat

The app needs, besides its own code/fonts/icons:

- phoneme tables (`phoneme-table.tsv`, `*-phones.txt`, and the
  dictionaries in `clf-data`/`clf-data2`),
- duration models (`duration_*.dnni`),
- `instrument_controller.wasm`.

On desktop these come from the user's own Synthesizer V installation.
Committing Dreamtonics' data files into a public repo would
redistribute their assets, so the plan is: bundle only what we can
legitimately ship, and attach the rest as GitHub Release assets
supplied by the maintainer from their own installation (the same
way the desktop "Release" bundle is assembled today). The minimal
rendering tables are small; the full dictionaries (~tens of MB)
are only needed for lyric conversion features.

## Feasibility findings (from the current code)

Encouraging:

- Rust + egui/wgpu; the project already targets macOS, and most
  platform code is `cfg`-gated (Windows/macOS/Linux branches).
- cpal 0.18 has a real iOS backend (CoreAudio via `objc2-avf-audio`).
- `librnni` is pure-Rust container code (serde only, no arch asm).
- The R1 native renderer is portable C11 built with plain `cc`
  off-Windows; SSE explicitly undef'd. For iOS it must become a
  **static** archive (`.a`) linked into the binary instead of a
  `dlopen`ed `.dylib`.
- wgpu renders via Metal on Apple platforms.

Blockers / work items, in risk order:

1. **Voicebank decryption identity.** Session identity is derived
   from machine IDs (SMBIOS/IOPlatformUUID/machine-id in
   `src/synthesis/voice/session_identity/`). iOS needs a stable
   vendor UUID (keychain-persisted) feeding the same derivation,
   and it is unknown whether desktop-activated banks decrypt under
   a fresh iOS identity. **This is the go/no-go spike.**
2. **App shell.** eframe 0.36 has no turnkey iOS runner. Use the
   egui mobile-template pattern: winit's UIKit backend +
   egui-winit + wgpu, with a minimal ObjC/Swift `UIApplicationMain`
   shim in an Xcode project, Rust as staticlib. Touch input,
   safe-area insets, and mouse-first piano-roll ergonomics need work.
3. **Audio session.** AVAudioSession category/interruption/sample-rate
   glue (objc2), background-audio mode entitlement so playback
   continues when backgrounded/locked.
4. **Files & dialogs.** Sandbox paths (`src/platform.rs` needs an
   `ios` branch — the macOS `~/Library/Application Support` logic
   mostly carries over inside the container). `rfd` has no iOS
   backend: use `UIDocumentPickerViewController` with
   security-scoped bookmarks, or a pure-egui picker. Clipboard
   needs `UIPasteboard` (`arboard` has no iOS backend).
5. **Out of scope for v1:** VST3/ARA plugins (no desktop plugin
   formats on iOS; an AUv3 extension is a separate later project),
   desktop install auto-detection, OS file associations (use
   document types in Info.plist instead).

## Phases

| Phase | Goal | Gate |
|---|---|---|
| 0. CI compile spike | `cargo check` for `aarch64-apple-ios-sim` and `aarch64-apple-ios` green on a GitHub macOS runner (Xcode 27 where available); stub/gate unsupported desktop deps | ✅/❌ decision point |
| 1. Identity spike | A test voicebank decrypts/renders under a fresh iOS-style identity | **Go/no-go for the port** |
| 2. Bootable shell | Window + egui UI on simulator/device via winit/UIKit glue | UI navigable |
| 3. Audio | CPAL output, AVAudioSession glue, project playback + WAV export | A project makes sound |
| 4. Data/import UX | Documents/Voicebanks + Documents/Instruments layout, document-picker import, bundled phoneme/support resources | A real voicebank loads (subject to Phase 1) |
| 5. Parity & polish | Touch piano-roll ergonomics, ARM performance/thermals, background audio | Usable sideload build |
| 6. Distribution | Unsigned/sideloadable artifacts from CI; GitHub Releases | Others can install |

## CI notes

- Runner: `macos-26-intel` on GitHub-hosted runners (14 GB Intel pool;
  the `xcode-27` arm64 pool left jobs queued unassigned). The workflow
  selects `Xcode_27*.app` if present, otherwise the newest installed
  Xcode (currently 26.6 on the Intel image), and logs
  `xcodebuild -version`. A free-tier Codemagic config (`codemagic.yaml`,
  Xcode 27.0) is the fallback. Current fix queue and odds are tracked in
  the root [`PLAN.md`](../PLAN.md).
- A clang wrapper (`-arch arm64 -isysroot <sdk> -mios-*-version-min`)
  is exported as `CC` so the hand-rolled C builds in `native/` target
  iOS instead of macOS.
- No signing identities, provisioning profiles, or App Store Connect
  credentials are involved at any phase.
- Simulator builds cannot validate real audio hardware, GPU
  performance, or thermals — device testing needs a physical
  iPhone/iPad (provisioned sideload) at Phases 3+.
