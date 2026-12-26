# Native iOS port — plan & feasibility

Status: **Phase 0 complete** (run 49565434792: simulator check for lib/tests/
main binary and device library check both green). **Phase 1 simulator gate
complete** (run 49595312535): identity storage selftest, context-file/manual
identity imports and a real non-silent voicebank render all passed inside an
x86_64 iOS Simulator. **Phase 2 complete on simulator** (Codemagic build #8,
2026-12-15): the unsigned app installs, launches, stays alive, and renders
the real editor UI on an arm64 iOS Simulator (screenshot verified; required
clamping wgpu device limits to the simulator Metal adapter). Synced with
upstream **v1.2.2** (`8ac73ef`) in `abfd5bf`. **Phase 3 implemented**
(`56e0016`, build fix `7055d89`): AVAudioSession Playback/48 kHz setup in
the ObjC launcher, `UIBackgroundModes: audio`, CoreMIDI input through
`midir`'s iOS backend, and a headless audio/MIDI probe run by the simulator
smoke. **Phase 4 implemented** (`8fd6d3e`, `d53a251`): visible `Documents`
data layout, native iOS document pickers / save prompts / alerts,
`UIPasteboard` clipboard, and an unsigned arm64 Release device `.ipa`
produced by CI for sideloading. Codemagic build #9 produced the first device
IPA, but on iPadOS 27.2.1 UIKit terminated it at launch because the app did
not adopt the UIScene lifecycle. A minimal winit 0.30.13 backport plus an
`UIApplicationSceneManifest` fixed that crash: the Codemagic #11 IPA opens on
the iPad and audible output is confirmed. Native file/folder picker crashes
were diagnosed as winit run-loop observer re-entry during the synchronous
UIKit run-loop pump; `3d226b8` pauses the observers while pumping. Device test
of the CI run `50060743508` IPA (arm64 Release, verified) showed the crash is
gone but the picker then **hung**: the app had to be killed, which panicked in
winit's `terminated` observer ("`LoopExiting` happened while not processing
events InUserCallback"). The follow-up defers `presentViewController:` to the
next run-loop turn, pumps `UITrackingRunLoopMode` as well as the default mode
(UIKit delivers dialog touch tracking there), adds a 15 s watchdog when UIKit
never presents, guards `terminated`/redraws during the pump and logs every
step to `Documents/rynthvx-dialogs.log` for the next device round. That log
then proved the real cause: UIKit starts the presentation but never completes
it, because the egui frame runs inside `drawRect:` and the synchronous wait
blocks the frame CoreAnimation needs. Pickers are therefore being converted to
`App::pick_async`: the synchronous bridge runs on a worker thread, presents and
waits on the free main queue, and returns the result to the app through a
channel. A 15 s watchdog cancels any not-yet-converted synchronous dialog
instead of freezing. Synced with
upstream **v1.2.4** in `e4240a1`. Phase 7 step 1 (`a1619ec`) adds display-name
voice/instrument folder scanning and canonical import; the original
`Kasane Teto AI 2/{201,205}` folder scans both revisions under
`7618226c-...` with 0 warnings, and all 217 library tests pass. Phase 7 step 2:
dry-run install planner, verified atomic staged install, PC companion
server/client (`rynthvx-companion` CLI) and batch download queue are in
`def3f4f`; the iOS **Library Sources** dialog follows on top of them.
**GitHub Actions is back on `macos-26-intel`**
with x86_64 simulator builds because neither arm64 runner label acquired a
hosted runner. Codemagic remains the optional arm64/Xcode 27 cross-check.
Distribution model: **unpublished, GitHub-only**. No Apple signing,
no App Store/TestFlight. Builds are produced by GitHub Actions macOS
runners and distributed as artifacts/GitHub Release assets; on a real
device they are sideloaded with a free provisioning identity via
tools such as AltStore/SideStore (which re-sign locally).

☆*: .｡. o(≧▽≦)o .｡.:*☆

## Decisions

- Native on-device iOS app (Rust staticlib + thin Xcode/Swift shell),
  **not** emulation, streaming, or a web wrapper.
- Xcode 27 on the CI runner where available (workflow selects the
  newest installed Xcode, preferring `Xcode_27*.app`).
- User data layout inside the app sandbox, visible via Files
  (`UIFileSharingEnabled` + `LSSupportsOpeningDocumentsInPlace`, shown as
  "On My iPad > RynthVX"):
  - `Documents/Voicebanks/` — default voice library (`R3 AI 2/`,
    `R2 AI/`, `R2 AI Flat/`)
  - `Documents/Instruments/` — default instrument library
  - `Documents/Phonemes/` — phoneme tables (`clf-data/`, `clf-data2/`)
  - `Documents/Pronunciation Models/` — pronunciation models and optional R2
    STD `f0.dnni`
  - `Documents/Duration/` — shared `.dnni` duration models
  - `Documents/Scripts/` — app scripts
  - `Documents/Exports/` — default destination of save dialogs
  - `Documents/Imports/<uuid>/` — items copied in by the document picker
  - `Documents/rooms.drirpack` — room model pack
- Phoneme data and other small support resources bundled in the app
  or as Release assets (see "Bundled resources" below). Voicebanks
  and instruments themselves are **not** bundled (100 MB+ each) —
  users copy them into the Documents folders above, either directly in the
  Files app or through the app's first-run "Add folder/files" pickers.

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

1. **Model identity.** Earlier assumption that voicebanks are
   DRM-encrypted under a machine identity was wrong: voicebanks load and
   render without one. Identity is used only by SV2 duration stages, via
   the duration-tree root child `children[6]` (an affine 64->128
   projection of MSB-first identity bits added to the duration context).
   `import-context` persists a context file under
   `Library/Application Support/RynthV/context.json` in the app sandbox;
   `location.rs` verification now supports iOS (`O_NOFOLLOW`, `F_GETPATH`).
   **Finding:** all tested SV2 / SV2-compatible voicebanks have an
   all-zero identity projection matrix, so the projection output is a
   constant bias and identity does not change duration or audio (verified
   by identical SHA256 for identity 0 vs. nonzero on tested banks). The
   Phase 1 gate therefore proves context persistence + non-silent render;
   identity-sensitivity would require a bank with non-zero projection
   weights.
2. **App shell.** eframe 0.36 has no turnkey iOS runner. Use the
   egui mobile-template pattern: winit's UIKit backend +
   egui-winit + wgpu, with a minimal ObjC/Swift `UIApplicationMain`
   shim in an Xcode project, Rust as staticlib. Touch input,
   safe-area insets, and mouse-first piano-roll ergonomics need work.
3. **Audio session.** AVAudioSession category/interruption/sample-rate
   glue (objc2), background-audio mode entitlement so playback
   continues when backgrounded/locked.
4. **Files & dialogs.** Sandbox paths (`src/platform.rs` has an
   `ios` branch — the macOS `~/Library/Application Support` logic
   carries over inside the container for hidden config). `rfd` has no iOS
   backend: Phase 4 adds `ios/RynthVX/Bridge.m`, which presents
   `UIDocumentPickerViewController` / `UIAlertController` on the main
   thread and pumps the main run loop for the synchronous rfd-style API.
   Picked items are copied to `Documents/Imports/<uuid>/` (security scope
   is released after the copy) so paths persist across launches. Clipboard
   uses `UIPasteboard` (`arboard` has no iOS backend).
5. **Out of scope for v1:** VST3/ARA plugins (no desktop plugin
   formats on iOS; an AUv3 extension is a separate later project),
   desktop install auto-detection, OS file associations (use
   document types in Info.plist instead).

## Phases

| Phase | Goal | Gate |
|---|---|---|
| 0. CI compile spike | `cargo check` for `aarch64-apple-ios-sim` and `aarch64-apple-ios` green on a GitHub macOS runner (Xcode 27 where available); stub/gate unsupported desktop deps | **Done** (run 49565434792) |
| 1. Identity spike | Headless simulator smoke: context identity storage selftest + render a test voicebank under context-file/manual identity | **Done** (run 49595312535) |
| 2. Bootable shell | Window + egui UI on simulator/device via winit/UIKit glue (ObjC launcher + Rust staticlib, eframe `run_app`) | **Done** on arm64 simulator (Codemagic build #8, 2026-12-15): installs, launches, stays alive, renders the real editor. Needed wgpu limit clamp for the simulator Metal adapter. Safe areas/touch in Phase 5. |
| 3. Audio | CPAL output, AVAudioSession glue, project playback + WAV export; CoreMIDI input (USB-C / BLE-MIDI keyboards, hot-plug) | **Implemented** (`56e0016`, `7055d89`): Playback session + 48 kHz preferred rate + background audio, `midir` CoreMIDI on iOS, probe via `RYNTHVX_IOS_AUDIO_PROBE=1` in the smoke. The headless simulator probe hits an `AURemoteIO ... Initialize: RPC timeout` and remains a warning, not a build gate. Audible output is confirmed on the iPad; MIDI, background playback, and interruptions still need device tests. |
| 4. Data/import UX | Documents/Voicebanks + Documents/Instruments layout, document-picker import, bundled phoneme/support resources | **Implemented** (`8fd6d3e`, `d53a251`): visible `Documents` layout, native pickers/save prompts/alerts + pasteboard, unsigned device `.ipa` in CI. The fixed IPA launches, audio works, and the correctly nested Teto bank works on iPad. Native-picker crash fix `3d226b8` pending device confirmation. Display-name scanning/import implemented (`a1619ec`): voice and instrument folders named by display name recover stable identities from `meta.json` or the DNNI configuration (otherwise a deterministic name-derived id) and install into the canonical `<id>/<revision>` layout; upstream v1.2.4 merged in `e4240a1`. Dreamtonics support data is not committed - users copy their own `clf-data`/`clf-data2`, duration models, and `rooms.drirpack` into `Documents`. |
| 5. Parity & polish | Touch piano-roll ergonomics, ARM performance/thermals, background audio; **native iPadOS menu bar** using UIKit `UIMainMenuSystem`/`UIMenuBuilder` and keyless `UICommand` items, mirroring RynthVX's menus and forwarding them into the same Rust command actions as the egui menu (enabled/checked state stays synchronized; egui retains all keyboard shortcuts so UIKit does not consume text-editing shortcuts. On iPad the native menu replaces and hides the egui menu bar; egui is only a fallback where native menus are unavailable, never a second simultaneous menu); **note-selection commands** for Select All Notes and Select All Notes Before/After Playhead in the active piano-roll context; a **note eraser** mode that deletes a tapped/clicked note with normal undo history and can be assigned to Apple Pencil double-tap; Apple Pencil double-tap (Pencil 2+) and squeeze (Pencil Pro) gestures via `UIPencilInteraction`, assignable to user-chosen shortcuts in settings (native shim forwards events into the Rust app) | Usable sideload build on iPad; native menu replaces the egui bar without duplication and stays synchronized with shared Rust actions |
| 6. Distribution | Unsigned/sideloadable artifacts from CI; GitHub Releases | Others can install |
| 7. Library sources & companion downloads | PC companion library server and iOS product manager with icons, names, installed state, per-product revision selection, multi-select batch downloads, and local-PC / user-configured Internet Archive sources; verified atomic installs | Several selected products/revisions download from the chosen source and become usable without manual folder repair; no third-party library data is bundled or republished |
| 8. Optional cloud project handoff | Google Drive save/open with native least-privilege OAuth, local-first caching, resumable sync, revision/conflict detection, and portable project/dependency manifests | Desktop → iPad → desktop round trip preserves project data; offline and concurrent edits never silently overwrite work |

**Phase 5 implementation note (2026-12-18):** `ios/RynthVX/Menu.m` and
`src/ui/chrome/ios_menu.rs` now implement the native-menu snapshot/command
bridge, and the main layout uses per-frame UIKit safe-area insets while painting
the background across the full viewport. The egui menu row is hidden only after
the first successful native build. This is implemented but still awaits
real-iPad validation of menu presentation, command dispatch and insets.

## Planned library sources and PC companion

A small PC companion is the preferred first download source. It will share only
explicitly selected voice/instrument roots over local Wi-Fi, using Bonjour/mDNS
discovery and a short pairing code or QR code. Its local HTTP API will expose
catalog metadata, icons, revision file lists, sizes and hashes—not the whole PC
filesystem. It reuses the RynthVX scanner, enhanced to recover stable product
identities from metadata when folders use display names instead of UUIDs.

On iPad, a common product-manager UI will offer `This iPad`, `PC on local
network`, and `Internet Archive` sources. Each product shows its icon, name,
vendor, family/languages, installed state, and a revision selector. Users can
select several products and revisions into one download queue with per-item and
overall progress, cancel/retry, checksum verification, and clear error recovery.
Downloads stage in `Documents/Imports` and move into the canonical library layout
only after complete verification. Existing revisions are never deleted without
explicit confirmation.

Internet Archive is a later source adapter using a user-configured collection or
item URL and metadata mapping, not a hardcoded third-party catalogue. Voicebanks,
instruments, and Dreamtonics data remain user-supplied and are never republished
by the public repo. Implementation order: shared display-name scanner/canonical
install planner (display-name scanning and canonical `<id>/<revision>` installs
done in `a1619ec`; explicit dry-run install planner, atomic staged installer,
PC companion server/client and batch queue done in `def3f4f`), then PC companion
+ iOS batch downloads UI (first version: Settings > Resources > Library
Sources, manual LAN address/port + pairing code; Bonjour/QR discovery and the
Product Manager source switch remain), then Internet Archive.

## Planned Google Drive project handoff

An optional `Save to Google Drive` / `Open from Google Drive` feature will support
starting a project on desktop, continuing on iPad, and finishing on desktop.
Local saves remain the default and every cloud save lands locally first. Native
OAuth uses `ASWebAuthenticationSession` on iOS and the system browser/loopback on
desktop, least-privilege `drive.file` scope, and Keychain/OS credential storage;
no client secret or user token enters the repo.

A user-visible `RynthVX/Projects` Drive folder provides recents, cached offline
copies, sync status, and background/resumable transfers. Saves carry Drive
revision/checksum metadata and a last-synced base revision. Concurrent edits
produce explicit upload-newer/download-newer/keep-both choices or conflict
copies—never silent last-write-wins. A portable manifest uses relative asset
paths and voice/instrument product IDs and revisions. Large proprietary libraries
are not uploaded by default; missing products are resolved through the Phase 7
library manager, while user-owned project audio/assets can be included after a
size preview. The acceptance gate is a desktop → iPad → desktop round trip with
notes, automation, settings, assets, and dependencies intact, plus an offline
conflict test.

## Device picker crash and fix (in progress)

The `7a31372` picker-test IPA crashed on iPad when opening a folder picker:
`winit iOS bug ... ProcessingRedraws happened unexpectedly` in
`handle_main_events_cleared`, reached from `RynthvxPumpRunLoop` -> `drawRect:`.
The synchronous rfd-style dialog bridge pumps a nested run loop while winit is
inside a user callback (`InUserCallback`), so winit's run-loop observers try
to advance the state machine re-entrantly. Commit `3d226b8` adds an exported
`rynthvx_winit_ios_set_nested_run_loop_pump(bool)` flag to the vendored winit
backend; all three control-flow observers return early while `Bridge.m` pumps
`NSDefaultRunLoopMode` for a UIKit picker/alert, and `CFRunLoopWakeUp` runs
afterwards. A new IPA from CI run 50060743508 is pending on-device validation.

## CI notes

- Runner: GitHub's **`macos-26-intel`** pool (14 GB Intel) executes x86_64
  simulator binaries natively and cross-builds the arm64 device IPA. The
  workflow prefers Xcode 27 when installed and otherwise selects the newest
  available Xcode. The `xcode-27` and `macos-26` arm64 labels were abandoned
  after runs 49820867292 and 49824280922 failed to acquire hosted runners.
  Repository variables `RYNTHVX_IOS_RUNNER`, `RYNTHVX_IOS_SIM_TARGET`, and
  `RYNTHVX_IOS_SIM_ARCH` can select an Apple Silicon runner and arm64 simulator
  without another workflow rewrite. A free-tier Codemagic config
  (`codemagic.yaml`, M2, Xcode 27.0, 250 min/month) remains an optional manual
  fallback and native arm64 cross-check. Current fix queue and odds are tracked
  in the root [`PLAN.md`](../PLAN.md).
- Clang wrappers (`-arch <arch> -isysroot <sdk> -mios-*-version-min`) are
  exported as `CC` and target-specific Cargo linkers so hand-rolled C builds in
  `native/` target iOS instead of macOS. By default the workflow builds
  `rynthvx-synth`, the `rynthvx` lib test executable, and the simulator app
  shell for `x86_64-apple-ios`; the device target remains
  `aarch64-apple-ios`. The Cargo cache key includes the runner architecture so
  Intel and arm64 host artifacts never mix.
- Both CI pipelines also build an unsigned `aarch64-apple-ios` Release app
  (`LTO=false`, 16 codegen units, no debuginfo) with
  `scripts/build-ios-app.sh` and package it with
  `scripts/package-ios-ipa.sh` as `RynthVX-<version>-<build>-unsigned.ipa`
  (GitHub artifact `ios-device-ipa`, Codemagic `build/ios-device/*.ipa`).
- No signing identities, provisioning profiles, or App Store Connect
  credentials are involved at any phase.
- Simulator builds cannot validate real audio hardware, GPU
  performance, or thermals - device testing needs a physical
  iPhone/iPad (provisioned sideload) at Phases 3+.

## iPadOS 27 launch crash — UIScene lifecycle fix

The first arm64 device IPA launched through LiveContainer on an iPad16,1 running
iPadOS 27.2.1, but UIKit killed it with `EXC_BREAKPOINT`/`SIGTRAP` in
`UIApplicationEvaluateRuntimeIssueForNoSceneLifecycleAdoption`. Earlier app
smoke used an iOS 26.5 simulator, so it did not exercise this iOS 27 SDK
requirement.

The fix has two required parts:

- `ios/RynthVX/Info.plist` declares a single-scene
  `UIApplicationSceneManifest` with a default
  `UIWindowSceneSessionRoleApplication` configuration.
- `vendor/winit` is the published winit 0.30.13 crate with the minimal UIScene
  backport from upstream PR #4723, commit
  `94d6a23c425023810a0879aa7a03abb2e4f1decc`. When winit creates its
  `UIWindow`, it now attaches the window to the first connected `UIWindowScene`
  on iOS 13+ if no scene is assigned. Root `Cargo.toml` selects this copy with
  `[patch.crates-io]`; `vendor/winit/PATCHES.md` records provenance and removal
  instructions.

The manifest parses, host `cargo check -p rynthvx --lib --bins --tests` passes,
and all 206 library tests pass with the patched dependency. CI also extracts the
manifest from the built device app before packaging. These checks do **not**
prove the device crash is fixed: install the new IPA, not the earlier
`RynthVX-1.2.2-1-unsigned.ipa`, and verify launch on the iPad. If it still
fails, collect the new `.ips` plus `Documents/ios-startup.log` and
`Documents/crash.log` (startup/panic breadcrumbs were added in `b4ae1af`).

**Device follow-up:** the Codemagic #11 IPA contains both parts and now opens
through LiveContainer; the user also confirmed audible output. File/folder
pickers then exposed a separate freeze. `Bridge.m` now selects winit's own
`WinitUIWindow` before considering other key windows and uses the concrete
`NSDefaultRunLoopMode` while waiting for UIKit callbacks. This follow-up fix
still needs device verification. A downloaded R3 bank must also retain its
`R3 AI 2/<UUID>/<revision>` structure; placing revision folders directly under
a display-name folder such as `Kasane Teto AI 2` is not recognized.

## Phase 4 — data layout, native pickers, device IPA

### What changed

- **Data layout** (`src/synthesis/install/folders.rs`, `src/platform.rs`,
  `src/synthesis/duration_models.rs`, `src/scripting/mod.rs`,
  `src/app_entry.rs`): on iOS the install root is the app's `Documents`
  folder (`$HOME/Documents` in the container) instead of the hidden
  `Library/Application Support/RynthV/Library`. `voices_root()` is
  `Documents/Voicebanks`, instruments go to `Documents/Instruments`,
  phonemes are discovered in `Documents/Phonemes`, shared duration models in
  `Documents/Duration`, the room pack is `Documents/rooms.drirpack`, scripts
  live in `Documents/Scripts`, and the startup hook creates the visible
  folders so they appear in the Files app immediately. Desktop paths and
  behavior are unchanged.
- **Native dialogs** (`ios/RynthVX/Bridge.m`, `src/dialogs.rs`): the iOS
  `FileDialog` shim presents `UIDocumentPickerViewController` for single
  file, multiple file (with extension filters), and folder picks. Picked
  items outside the app are copied into `Documents/Imports/<uuid>/` while
  the security-scoped access is active; items already inside `Documents`
  are returned as-is. `save_file()` shows a `UIAlertController` text-field
  prompt for the file name and returns a path under `Documents/Exports/`
  (or the project's existing Documents subfolder), so exported WAV/MP3/MIDI/
  UST and `.rvp` saves are visible in Files. `MessageDialog` maps to
  `UIAlertController` with the requested buttons. Because the app's main
  thread is winit's UIKit run loop, the bridge presents on the main thread
  and pumps `NSRunLoop` until the delegate/action handler fires; winit
  queues re-entrant UI events instead of re-entering egui. The Open action
  runs on a worker thread, so bridge entry points use `dispatch_sync` to
  the main queue when called off the main thread.
- **Clipboard** (`src/os_clipboard.rs`): `UIPasteboard` through the same
  bridge (script `clipboard.get`/`clipboard.set`).
- **Scripts folder action** (`src/ui/scripts/actions.rs`): uses
  `platform::open_in_file_manager` instead of spawning a desktop opener, so
  iOS gets the "browse On My iPad > RynthVX" message.
- **Device IPA** (`scripts/package-ios-ipa.sh`, `.github/workflows/ios.yml`,
  `codemagic.yaml`): CI builds the arm64 `iphoneos` Release app and zips
  `Payload/RynthVX.app` into `RynthVX-<version>-<build>-unsigned.ipa`.

### Sideloading the unsigned IPA (AltStore / SideStore)

No signing credentials are used in CI. The `.ipa` is unsigned and must be
re-signed locally with the user's own free Apple ID.

1. Get the IPA:
   - **GitHub Actions (primary, free for public repos):** open the latest
     successful run of "iOS build + smoke" on `feat/ios-ci-spike` (Intel runner,
     x86_64 simulator checks, arm64 device IPA), download the
     `ios-device-ipa` artifact, unzip it, and locate
     `build/ios-device/RynthVX-1.2.2-1-unsigned.ipa`. Check the run's
     `ios-scene-manifest.log` before replacing the older device IPA.
   - **Codemagic (optional fallback, 250 free M2 min/month):** start the
     `ios-app-smoke` workflow on the same commit and download
     `build/ios-device/RynthVX-1.2.2-1-unsigned.ipa` from the artifacts.
2. Install **AltStore** (Windows/Mac companion) or **SideStore** on the
   iPad, sign in with the Apple ID used for sideloading, and connect the
   iPad (AltStore over USB/Local Wi-Fi, SideStore with its pairing file).
3. Import the `.ipa` into AltStore/SideStore and install it. Free Apple IDs
   limit active sideloaded apps to 3 and provisioning to 7 days; AltStore/
   SideStore refresh in the background.
4. On the iPad, if prompted, trust the developer certificate under
   **Settings > General > VPN & Device Management**.
5. The app is `com.rynthvx.RynthVX-iOS` (display name RynthVX). Bundle ID
   and version are fixed in `ios/RynthVX/Info.plist`; bump
   `CFBundleVersion` for each new sideload if AltStore does not recognize
   an upgrade.

### Putting data into the app (Files app)

The app's Documents folder is visible as **On My iPad > RynthVX** in the
Files app (and in Finder/iTunes file sharing). On first launch it contains
`Voicebanks`, `Instruments`, `Phonemes`, `Duration`, `Scripts`, and
`Exports`.

| Data | Put it here | Notes |
|---|---|---|
| Voicebanks | `Documents/Voicebanks/` | Same layout as desktop `Library/Voices` (`R3 AI 2/<id>/<rev>/*.dnni`, `R2 AI/...`, `R2 AI Flat/...`) |
| Instruments | `Documents/Instruments/` | Same layout as desktop `Library/Instruments` |
| Phonemes | `Documents/Phonemes/` | Copy `clf-data/` and `clf-data2/` from the desktop library (Windows: `%LOCALAPPDATA%\RynthV\Library\Phonemes`) |
| Duration models | `Documents/Duration/` | `*.dnni` files from the desktop folder (Windows: `%LOCALAPPDATA%\RynthV\models\duration`), or an installed SynthV's duration models |
| Room pack | `Documents/rooms.drirpack` | From the desktop library (`%LOCALAPPDATA%\RynthV\Library\rooms.drirpack`) / Instrument X install |
| Scripts | `Documents/Scripts/` | `.js` / `.lua` scripts |

Alternatively, on the first-run "Extra files" page use **Add folder.** /
**Add files.** / **Add file.**; the native picker copies the selection into
the right folder (picked items first land in `Documents/Imports/<uuid>/`).
On the "Official apps" page, automatic desktop app detection is not
available on iOS; add a folder via the picker or skip to the Files page.
Files exported from the app (vocals WAV/MP3, MIDI, UST, projects) are saved
to `Documents/Exports/` (or the project's existing folder) after the save
name prompt.

**Voicebanks on an external disk:** Settings > Resources > Voices > **Add
Folder...** can pick a voicebank folder outside the app (an external drive or
another Files provider). Such folders are linked in place, not copied: the app
saves a security-scoped bookmark in `NSUserDefaults` and resolves it at launch
and on every scan, so the folder stays readable after a restart and after the
drive remounts. If the drive is unplugged, voices already loaded stay in
memory and usable, other folders keep working, and the voice list refreshes
by itself when the drive returns. Folders inside `Documents/` keep using the
local path directly.

## Phase 1 simulator smoke

`scripts/ios-smoke.sh` runs inside an iOS Simulator booted with
`xcrun simctl`. GitHub Actions currently uses x86_64 binaries on
`macos-26-intel`; Codemagic explicitly overrides the scripts to use arm64
binaries on its M2 runner. **Verified result:** run
**49595312535** passed all steps: selftest; context-file identity
`0x1122334455667788`; manual identity `0x0f1e2d3c4b5a6978`; restore; and a
`Kasane Teto` SV2-compatible render producing 48 kHz mono, 72,000 frames /
1.5 s, RMS 0.274678, peak 4.172861, 288,058-byte WAV with SHA-256
`e6182b5a4a4e262053c71f6a792fb8f298d61f40d4f37d8abf8101709b376fc7`.
The earlier run 49582980435 passed the selftest but skipped the render
because the fixture was configured only after that job had started.

The smoke steps are:

1. `rynthvx-synth --help` (process starts and prints usage).
2. The lib test binary runs
   `synthesis::voice::session_identity::imported::storage::tests::saved_context_round_trip_verifies_open_paths`
   (`--exact`), exercising save -> `F_GETPATH` verify -> load -> save on
   the simulator.
3. If a voicebank fixture is present: `inspect-voice`, import a source
   context file (`--context-file`), verify
   `$HOME/Library/Application Support/RynthV/context.json`, import a manual
   `--identity`, verify it again, restore the source-context identity, then
   `render-score` a 1-note `ah l ow` score with
   `--duration-identity 0x1122334455667788`. Checks assert nonzero frames,
   RMS > 1e-4, peak > 1e-3, finite float32 samples, and matching identity
   metadata in the report. It deliberately does **not** assert a
   difference from identity 0 (all tested banks have zero identity
   projection weights). Logs, JSON reports and the WAV are uploaded as the
   `ios-smoke-results` artifact; the decrypted fixture and temporary
   `simhome` are deleted on exit.

### Supplying the voicebank fixture (not committed)

Dreamtonics voicebank data must not be committed. The workflow reads:

- repository variable `RYNTHVX_FIXTURE_URL`: URL to an encrypted archive
  (e.g. a release asset on this unpublished repo), and
- repository secret `RYNTHVX_FIXTURE_KEY`: its passphrase.

Without both, the smoke test still runs the CLI + identity selftest and
reports the render as `skipped` in `smoke-summary.json`.

Expected archive: OpenSSL AES-256-CBC with PBKDF2 (200000 iterations),
decrypting to a `.tar.gz` containing one SV2 / SV2-compatible revision
directory (with `.dnni` files and `english-arpabet` support). Example
packaging from Git Bash/WSL on the user's machine:

```sh
# Pick a bank revision dir, e.g. Kasane Teto AI 2: <databases>/<uuid>/201
tar -czf sv2-fixture.tar.gz -C "<databases>" "<uuid>/201"
openssl enc -aes-256-cbc -salt -pbkdf2 -iter 200000 \
  -in sv2-fixture.tar.gz -out sv2-fixture.tar.gz.enc \
  -pass pass:'<long random passphrase>'
```

Upload `sv2-fixture.tar.gz.enc` as a release asset (or any URL the runner
can fetch), set the two GitHub settings, then re-run the workflow. With a
fine-grained token or assistant access this packaging/upload can also be
done locally from the user's installed bank after approval.
