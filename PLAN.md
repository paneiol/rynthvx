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
| Phase 0 `cargo check` green for both iOS targets | **done** | Run **49565434792** passed: simulator check (`--lib --tests --bin rynthvx`, `aarch64-apple-ios-sim`) and device check (`--lib`, `aarch64-apple-ios`). Every failure so far was mechanical: desktop-only crates (`rfd`, `trash`, `arboard`, `midir`), Lua `system()`, and iOS cfg assumptions. |
| Bootable native shell (egui UI interactive in simulator + device) | **simulator gate done** | Codemagic arm64 build #8 (2026-12-15): the unsigned app installs, launches, stays alive, and renders the real editor UI in the iOS Simulator (screenshot verified). Required clamping wgpu device limits to the simulator Metal adapter (`max_inter_stage_shader_variables` 15). Touch/safe-area polish and real-device checks remain (Phases 3–5). |
| Audio playback + WAV export on device | **~55-65%** | `cpal` 0.18 has an iOS CoreAudio backend; `AVAudioSession` category/interruption/background-audio glue and real-device testing are still needed. |
| Real voicebanks render (with context-file / manual identity import) | **simulator gate done** | Run **49595312535** passed on an x86_64 iOS Simulator: context-file/manual identity imports persisted, and a real SV2-compatible Kasane Teto bank rendered a non-silent 1.5 s WAV with explicit duration identity. Physical-device audio/performance remains for later phases. |
| Automatic SynthV *session* import on iOS | **~35–50%** | Automatic session decode is Windows‑x64-only (SMBIOS + Blowfish). On iOS this likely stays "import a `context.json` or enter the identity/key" unless a separate identity strategy is built. Not required to render voicebanks. |
| Usable, sideloadable app you'd actually use (touch UX, import, ARM perf) | **~35–50%** | Touch piano-roll ergonomics, document picker, ARM/memory/thermal tuning, and the long tail of desktop assumptions. |

**Overall:** feasible, nothing fundamental has blocked it yet, but the odds of a
polished usable app depend mostly on UI/shell effort and real-device testing,
not on the synth core. Do Phase 1 + Phase 2 as early go/no-go gates before
investing in polish.

## Current status

- Branch: `feat/ios-ci-spike` (from upstream `ada2679`, independent of desktop
  fixes on `fix/instrument-rev101-vocabulary`; synced with upstream
  **v1.2.2 / `8ac73ef`** in `abfd5bf`).
- CI workflow: `.github/workflows/ios.yml` runs on **`macos-26-intel`** and
  executes x86_64 simulator binaries while cross-building the arm64 device IPA.
  The `xcode-27` and `macos-26` arm64 labels both failed to acquire hosted
  runners, so the Intel pool is again the default. Repository variables can
  override the runner, simulator Rust target, and architecture together.
- Optional fallback/cross-check: `codemagic.yaml` (Codemagic free tier, 250 Mac
  mini M2 min/month, Xcode 27.0, native arm64 simulator builds).
- **Beta release published (2026-12-19):** GitHub prerelease
  [`iOS-beta-release`](https://github.com/paneiol/rynthvx/releases/tag/iOS-beta-release)
  ("iOS v0.1.0-beta") with the unsigned sideload IPA
  `RynthVX-0.1.0-beta-unsigned.ipa` (17,517,252 bytes). Later CI builds are
  still downloaded from run artifacts and are not attached to the release
  automatically.
- Phase 0 is **complete**: run **49565434792** (`972cdb6`) passed both the
  simulator check (`--lib --tests --bin rynthvx`, `aarch64-apple-ios-sim`)
  and the device library check (`--lib`, `aarch64-apple-ios`). Fixed in
  Phase 0:
  1. `rfd` target-gated off iOS; dialog call sites routed through
     `src/dialogs.rs` (cancelled-result stubs on iOS).
  2. `trash` shim (`src/trash.rs`: confirmed product removal deletes directly
     on iOS) and crate gated off iOS.
  3. `arboard` shim (`src/os_clipboard.rs`, used by script clipboard actions)
     and crate gated off iOS. Note: eframe → egui-winit still pulls `arboard`
     on iOS for its `clipboard` feature, but it compiles.
  4. ~~MIDI input gated off iOS~~ — superseded in Phase 3: `midir` 0.11.2
     ships a CoreMIDI backend for `target_os = "ios"`, so MIDI input is
     enabled on iOS through the normal `midir` path (see Phase 3 below).
  5. Vendored Lua compiled with `LUA_USE_IOS` (already supported by the
     vendored `luaconf.h`/`loslib.c`, stubs `system()`).
  6. R1 renderer built as static `libr1_llsm2.a` and linked on iOS;
     `renderer.rs` calls `r1_llsm2_*` symbols directly instead of `dlopen`.
     R1 STD resource resolution on iOS skips the dylib probe and uses the app
     executable as the renderer identity.
  7. `platform.rs`: iOS `config_root` under container
     `Library/Application Support`; `open_in_file_manager` returns unsupported.
  8. `wgpu` metal feature enabled for the iOS target.

### Phase 1 complete (simulator gate)

1. **Identity context on Apple targets:** `session_identity/imported/location.rs`
   now builds its `O_NOFOLLOW` flag (`0x100`) and `F_GETPATH` verification
   branch for `target_os = "ios"` as well as macOS. Added
   `saved_context_round_trip_verifies_open_paths` in
   `imported/storage.rs` (temp-dir save -> verify -> reload -> save again).
2. **Identity finding:** `duration` stages only use identity in the
   duration-tree root child `children[6]`, an affine 64->128 projection of
   the MSB-first identity bits. In every locally tested SV2 / SV2-compatible
   bank the projection weight matrix is all zeros, so the output is a
   constant bias independent of identity. `--duration-identity 0` and a
   nonzero identity produced identical WAV bytes for tested banks/phrases.
   The Phase 1 gate therefore checks context persistence plus a non-silent
   render, not an audio difference between identities. (A bank with a
   non-zero identity projection would be needed to demonstrate that.)
3. **Simulator smoke:** `scripts/ios-smoke.sh` runs on an iOS Simulator via
   `xcrun simctl spawn`. GitHub Actions uses x86_64 binaries on
   `macos-26-intel`; Codemagic explicitly overrides the script to use native
   arm64 binaries on M2. It checks `--help`, runs the identity selftest test
   binary, and, when a voicebank fixture is configured,
   imports a source context file and a manual `--identity`, verifies
   `$HOME/Library/Application Support/RynthV/context.json`, renders a
   1-note `ah l ow` phrase with `--duration-identity 0x1122334455667788`, and
   asserts the WAV is non-silent.
4. `.github/workflows/ios.yml` builds `rynthvx-synth` and the lib test binary
   for the configured simulator target (`x86_64-apple-ios` by default), boots a
   simulator, and runs the smoke script. Run
   **49582980435** passed the CLI/selftest (render skipped because the fixture
   was not configured when that job started). After configuring the fixture,
   run **49595312535** passed the complete gate:
   - selftest: passed;
   - context-file identity `0x1122334455667788`: imported and verified in
     `$HOME/Library/Application Support/RynthV/context.json`;
   - manual identity `0x0f1e2d3c4b5a6978`: imported and verified;
   - `Kasane Teto` SV2-compatible (model version 1) render with explicit
     `0x1122334455667788`: 48 kHz mono, 72,000 frames / 1.5 s, RMS 0.274678,
     peak 4.172861, 288,058-byte WAV, SHA-256
     `e6182b5a4a4e262053c71f6a792fb8f298d61f40d4f37d8abf8101709b376fc7`.
   The debug x86_64 simulator render took ~173 s; this is not a device
   performance benchmark.
5. **Fixture configured:** raw Dreamtonics voicebanks are not committed. The
   repo variable `RYNTHVX_FIXTURE_URL` points to encrypted release asset
   `sv2-fixture.tar.gz.enc` on tag `ios-smoke-fixture-v1`; secret
   `RYNTHVX_FIXTURE_KEY` holds the passphrase. The archive is openssl
   AES-256-CBC/PBKDF2 (200000 iterations) and contains one SV2-compatible
   bank revision dir. Packaging steps are in
   [`docs/IOS_PORT_PLAN.md`](docs/IOS_PORT_PLAN.md). Without these settings
   the workflow still runs the selftest and reports render as skipped.

### Phase 2 complete (simulator gate)

- `crates/ios_shell` staticlib (`rynthvx_ios_main`) + tiny ObjC launcher
  (`ios/RynthVX/main.m`); winit calls `UIApplicationMain` via eframe's
  `run_app`. XcodeGen project (`ios/project.yml`), unsigned build with
  `CODE_SIGNING_ALLOWED=NO`, desktop app icon as the iOS icon set.
- Shared startup extracted to `src/app_entry.rs` (desktop `main` and iOS
  shell use the same path; file-association registration skipped on iOS,
  font loader falls back to egui's embedded faces).
- First boots exited cleanly ~4 s in: simulator Metal caps
  `max_inter_stage_shader_variables` at 15 vs wgpu's requested 16, failing
  device creation (eframe exits 0 on the error path, hiding it). Fixed by
  clamping requested limits to the adapter's via `or_worse_values_from`.
  Also fixed the smoke script's false-pass/false-fail modes (procinfo
  output check, PID via `launchctl list`, `--console` stderr capture).
- **Verified (Codemagic build #8, arm64 simulator, 2026-12-15):** app
  installs, launches, stays alive past the 12 s startup check, and renders
  the real editor (first-run language dialog visible). Screenshot in that
  build's artifacts. Known cosmetic issue: no safe-area insets yet (status
  bar overlaps the menu row) — Phase 5.

### Phase 5 native menu/safe-area implementation (native menu verified on iPad)

- `ios/RynthVX/Menu.m` installs a `UIMainMenuSystem` build handler at launch
  on iOS/iPadOS 26+, removes the default system menus, and builds the app,
  File, Edit, View, Modify, Articulation, Auto-Process, Project, Transport,
  Scripts and Help menus from a Rust JSON snapshot. Inline sections preserve
  separators/headers; enabled and checked states are rebuilt only on change.
- `src/ui/chrome/ios_menu.rs` mirrors the existing egui actions with stable
  command ids, including recent projects, export formats, voices, tracks,
  groups, articulations and scripts. Native commands use the same modal guard
  as keyboard shortcuts and wake egui through its repaint callback.
- Native items intentionally have no `UIKeyCommand` equivalents in v1: egui
  keeps handling all shortcuts, including text-field Cmd/Ctrl+A/C/V/X/Z.
- `App::draw_layout` paints the full viewport but lays out controls inside
  per-frame UIKit safe-area insets. When the native menu reports a successful
  build, the 27 pt egui menu row is omitted; it remains the fallback on older
  iOS versions or if native setup fails.
- CI run `50357799582` passed simulator checks, the native app-shell launch and
  the unsigned arm64 device build (`1c64969`); the Windows run `50357799314`
  also passed. The user then confirmed on iPadOS 27.2.1 via LiveContainer
  (2026-12-18) that the native iPadOS menu works. The iPhone simulator only
  logged launch-observer installation and does not exercise the iPadOS menu
  bar, so the physical iPad is the valid gate for this feature. A broader
  per-action and external-keyboard shortcut sweep can continue as polish.

### Instrument controller v1 fallback & iPad resource setup (verified on iPad)

- Cherry-picked `004f731` onto `feat/ios-ci-spike` as `deae31e`
  (`fix(instruments): fall back to v1 performance controller protocol`) so the
  app works with older protocol-v1 `instrument_controller.wasm` bundles instead
  of failing with `"Unsupported instrument controller protocol"`.
- `cargo test --lib` passed (242 passed, 0 failed); pushed to `origin`
  (CI runs: iOS `50494728847`, Windows `50494728907`).
- Physical iPad setup confirmed working on LiveContainer (2026-12-19):
  - **Local instrument performance:** copying `instrument_controller.wasm`
    (182,523 bytes) into
    `<App Container>/Library/Application Support/RynthV/models/instrument-performance/`
    unlocks **Offline Performance (Experimental)** and lets `Jazz Alto Saxophone 1`
    render cleanly with no auxiliary `.dnni` required.
  - **R3 AI 2 phoneme data:** copying `clf-data2/` (must contain
    `phoneme-table.tsv`, from Synthesizer V Studio 2 Violet rather than 2 Pro's
    `clf-data/`) into `Documents/Phonemes/` allows Kasane Teto AI 2 to load.

### Phase 5 vocal note eraser (implemented, device validation pending)

- Reused the existing instrument-note eraser for vocal groups instead of adding
  a parallel implementation. Vocal tracks now expose the eraser toolbar button
  and `Alt+5`; `NoteErase` is no longer reset to the draw tool each frame.
- A press selects the vocal group actually hit before starting the stroke, so
  erasing works across the multi-group piano roll. Dragging over additional
  notes removes them in the same editor transaction, producing one normal undo
  entry per stroke. Existing instrument-note behavior is unchanged.

### Phase 5 note-selection commands (implemented, device validation pending)

- `Editor::select_all_notes`, `select_notes_before(playhead)` and
  `select_notes_after(playhead)` operate on the active group's visible notes.
  Before/after use whole-note ranges (ending at/before or starting at/after the
  playhead), so a note straddling the playhead belongs to neither.
- The Edit menu (egui and the native iPadOS menu snapshot) exposes **Select All
  Notes** (`Ctrl+Shift+A`), **Select All Notes Before Playhead**
  (`Shift+Alt+←`) and **Select All Notes After Playhead** (`Shift+Alt+→`).
  They are enabled only in the piano-roll note context: not during track/group
  focus, dynamics, parameter-lane, phoneme or pitch-anchor contexts, and not on
  audio tracks. Defaults live in the shortcut catalog and are handled by
  `chrome::shortcuts` and `ios_menu::dispatch`.

### Phase 5 Apple Pencil gestures (implemented, device validation pending)

- `ios/RynthVX/Pencil.m` (booted from `main.m`) attaches one
  `UIPencilInteraction` to winit's root view once the winit window becomes
  visible/key (retried on app activation). Double-tap (kind 0) and squeeze
  (kind 1) go through `rynthvx_ios_pencil_event` in `src/ui/pencil.rs`; squeeze
  acts on `UIPencilInteractionPhaseEnded`. iOS 17.5+ uses
  `pencilInteraction:didReceiveTap:` / `pencilInteraction:didReceiveSqueeze:`;
  the legacy `pencilInteractionDidTap:` covers iOS 15-17.4 and is ignored on
  17.5+ so one double-tap cannot enqueue twice.
- `pencil::update` polls the bounded gesture queue right after the native menu
  poll and uses `App::menu_commands_allowed`, so gestures never fire through a
  modal. Actions: Off, Undo, Redo, Play / Pause, Toggle Eraser (restores the
  previous non-eraser tool; `PitchErase` on instrument pitch tools, `NoteErase`
  elsewhere), Switch Tool (select <-> draw within the active family), Loop
  Playback, Metronome.
- Settings > Shortcuts gains an iOS-only **Apple Pencil** section with
  **Double Tap** and **Squeeze** dropdowns persisted as
  `preferences.pencil_double_tap` / `preferences.pencil_squeeze` (default Off;
  existing preferences without the fields load as Off). Rows come from
  `shortcuts::layout::action_row`, which is compiled on desktop too so the
  layout stays type-checked locally.
- Device check: double-tap and squeeze trigger their assigned actions, Toggle
  Eraser restores the previous tool, and the choices survive an app restart.

### Phase 5 mouse, trackpad, and hardware keyboard support (implemented, device validation pending)

- Audited `vendor/winit/src/platform_impl/ios/view.rs`: vendored winit 0.30.13
  only delivers `UITouch` (primary pointer) and `UIKeyInput` (`insertText:` /
  `deleteBackward`), with no hover, scroll-wheel/trackpad scroll, secondary
  button, or `pressesBegan:`/`pressesEnded:` hardware-key handling.
- Implemented native bridge following the `Pencil.m` / `src/ui/pencil.rs`
  pattern (no `vendor/winit` edits required):
  - `src/ui/ios_input.rs` (registered in `src/ui/mod.rs`): bounded queue
    (limit 256), USB HID usage (`UIKeyboardHIDUsage`) -> `egui::Key` mapper,
    Shift/Ctrl/Alt/Cmd modifier decoding (`command` set for Cmd or Ctrl),
    repaint wake via `register_context`, and `apply_raw_input` draining into
    `egui::RawInput::events`. Exported C ABI functions under
    `#[cfg(target_os = "ios")]`: `rynthvx_ios_pointer_hover`,
    `rynthvx_ios_pointer_scroll`, `rynthvx_ios_pointer_zoom`,
    `rynthvx_ios_pointer_secondary`, `rynthvx_ios_key_event`,
    `rynthvx_ios_set_modifiers`.
  - `src/app.rs`: `eframe::App::raw_input_hook` registers the `Context` and
    calls `ui::ios_input::apply_raw_input(ctx, raw_input)`.
  - `ios/RynthVX/Input.m` (booted from `ios/RynthVX/main.m` via
    `rynthvx_ios_input_boot()`): attaches non-interfering gesture recognizers
    to `WinitUIView` (`shouldRecognizeSimultaneouslyWithGestureRecognizer:`
    returns `YES`): `UIHoverGestureRecognizer` (hover), scroll-only
    `UIPanGestureRecognizer` (`allowedScrollTypesMask = UIScrollTypeMaskAll`,
    `allowedTouchTypes = @[]`, `maximumNumberOfTouches = 0`), and
    `UILongPressGestureRecognizer` (`allowedTouchTypes =
    @[@(UITouchTypeIndirectPointer)]`, `minimumPressDuration = 0.0`,
    `numberOfTouchesRequired = 1`). `UIGestureRecognizer` has no
    `buttonMaskRequired` property, so `RynthvxInputHandler` filters the
    secondary recognizer with `event.buttonMask` in
    `gestureRecognizer:shouldReceiveEvent:` and `buttonMask` in
    `gestureRecognizerShouldBegin:`. Also hooks
    `pressesBegan:withEvent:` / `pressesEnded:withEvent:` /
    `pressesCancelled:withEvent:` on `WinitUIView`, forwarding `UIKey.keyCode`
    and `modifierFlags` while still calling the original IMP.
- `cargo test --lib` passed (246 passed, 0 failed; includes 4 new
  `ui::ios_input::tests::*`). Objective-C (`ios/RynthVX/Input.m`) still needs
  macOS CI compilation + physical iPad validation.
- **Pending device checks:** hover feedback, right-click context menus,
  scroll-wheel / two-finger trackpad pan, `Cmd`/`Ctrl` shortcuts, spacebar
  transport, arrows/modifiers note selection & nudging, and verifying text
  fields don't double-insert keys from both `insertText:` and `UIPress`.
- **Remaining:** trackpad pinch-to-zoom (`rynthvx_ios_pointer_zoom` is exported
  on Rust side but not yet wired in `Input.m`); native iPadOS menu items stay
  keyless in v1 so egui keeps owning keyboard shortcuts.

### Phase 5 note copy/paste fix and piano-roll Pan tool (`6a8b7da`, verified on iPad)

- **Copy/paste root cause:** copying notes writes the full payload through
  `clipboard::transport`, whose `path()` had no iOS branch, so every copy failed
  with "Clipboard directory is unavailable." iOS now uses the app container's
  `Library/Application Support/Dreamtonics/shared/clipboard`, like macOS.
- **Hardware shortcuts:** the `ios_input` bridge injects raw `Key` events, so
  egui-winit never turned Cmd/Ctrl+C/X/V into clipboard events. `drain_into_raw_input`
  now emits `Event::Copy` / `Event::Cut` for those chords and returns whether a
  paste was requested; `apply_raw_input(ctx, raw_input)` then sends
  `ViewportCommand::RequestPaste`. Shift/Alt variants still pass through as keys.
- **Known limit:** egui-winit has no `arboard` backend on iOS, so copy/paste works
  inside RynthVX only. Sharing text with other apps would need the existing
  `UIPasteboard` bridge (`os_clipboard.rs`) wired into the normal copy/paste path.
- **Pan tool:** `piano::Tool::Pan` (hand icon `assets/icons/hand.svg`, `Alt+6`,
  button at the end of the vocal-track editing tools). A primary-button or touch
  drag on the piano canvas pans the view horizontally and vertically; note
  select/draw/erase, pitch tools and the context menu are skipped while it is
  active. Status bar hint "Pan the Piano Roll"; `alternate_tool(Pan)` returns to
  `NoteSelect`.
- **Pan tool follow-up (`0de973e`, verified on iPad; touch pinch verified, trackpad pinch untested - no trackpad available):** the instrument
  piano roll has a Pan button too (tool group is now 4 buttons); `Alt+6` is in the
  shortcut catalog (`pan-tool`) and the chrome Alt-number list. While the tool is
  active, `view_pan.tool` makes the parameter lanes, graph surfaces, phoneme lane
  and instrument dynamics lane use `Sense::hover()` so a drag pans instead of
  editing. The arrangement view does not follow the tool.
- **Pinch zoom:** `timeline::scroll` zooms the time axis around the pointer.
  `pinch_factor` multiplies raw `Event::Zoom` events and otherwise falls back to
  egui's two-finger `multi_touch().zoom_delta` (clamped 0.5-2.0 per frame).
  `Input.m` gains a `UIPinchGestureRecognizer` that forwards per-step scale to
  `rynthvx_ios_pointer_zoom`; nothing called winit's `recognize_pinch_gesture`, so
  trackpad pinch never reached egui before. Raw events win over the multi-touch
  fallback, so a pinch is never applied twice.
- **Decided against:** cross-app paste through `UIPasteboard`.
- **CI split:** `ios.yml` now has two parallel jobs. `ios-device` builds and
  uploads the IPA (`ios-device-ipa`, ~25 min); `ios-check` keeps the simulator
  checks, smoke test and app-shell launch (`ios-smoke-results`). The IPA no
  longer waits on or depends on the simulator steps, and the redundant device
  `cargo check` was dropped because the Release build compiles the same code.
- **Release attach:** a manual run of "iOS build + smoke" with `publish_release`
  set uploads the device IPA to the `iOS-beta-release` prerelease (`ios-release`
  job, `--clobber`, needs `ios-device`). Plain pushes never touch the release.
- **CI hang guard:** run `50633720525` stalled for ~90 min in "Ensure Rust and
  iOS targets" and needed a force-cancel plus re-run. `ios.yml` now sets
  `timeout-minutes` on the job (150) and on every step.

### Piano-roll toolbar position, 3-component R2 STD pitch models, CI fixes

- **Toolbar position (`37f208a`):** Settings > Editor > Layout has "Piano Roll
  Toolbar Position": Top (default) or Bottom. In Bottom mode `piano_stack`
  puts the 32 px toolbar at the bottom edge of the piano-roll panel, with the
  lane tabs directly above it; the piano canvas and lanes anchor between the
  tabs and the toolbar. Not yet device-tested.
- **R2 STD pitch models with 3 learned components:** Luka V4 Soft JP (v100,
  built in SVDC2) failed to load with "zero/two learned pitch model
  components". Its `*.gmmpt` models declare 3 learned components (one per other
  pitch anchor of {G3, C4, E4, A4}) and store them out of ascending `upper`
  order. The parser now accepts any learned-component count and `selector()`
  sorts the entries by pitch bound (the zero-delta anchor is the components'
  `lower` frequency). Verified with `rynthvx-std`: a `--demo` render of
  `Luka V4 JP/voice.nofs` produced 5 notes, 8 phones, 0 note errors and a
  4.05 s non-silent 48 kHz WAV. Unit tests cover 3-component ordering and
  interpolation. The bank has no embedded pitch model, so it still needs the
  shared `f0.dnni` like other R2 STD voices.
- **CI observations (run `50669919913`, dispatch with `publish_release=true`):**
  `ios-device` succeeded in ~12 min. `ios-check` flaked with exit 141:
  `launchctl list | awk ... {print $1; exit}` closed the pipe early and
  `pipefail` killed the script; awk now reads to EOF. `ios-release` failed
  before contacting the release because `ls ipa/build/ios-device/*.ipa
  ipa/*.ipa | head -1` returned 2 (unmatched second glob under pipefail); it
  now collects existing IPAs with `nullglob`. Both fixes verified in the
  push run for `458bf3e` (`50762887519` iOS, `50762887530` Windows, both
  green). `ios-release` was confirmed end to end by dispatch run
  `51033119170` on `313310f`: all three jobs succeeded and the release job
  attached `RynthVX-1.2.2-1-unsigned.ipa` to `iOS-beta-release` (the older
  `RynthVX-0.1.0-beta-unsigned.ipa` asset is still on the release).
- **Duplicate voicebank copies across scan roots:** a bank installed both in
  `AppData\Local\RynthV\Library\Voices\<family>\<id>\<rev>` and in
  `AppData\Roaming\Dreamtonics\Synthesizer V Studio 2\databases\<id>\<rev>`
  (two real copies, e.g. Koharu Rikka AI 2 200.1 at ~132 MB each) was reported
  as "Voicebank .../rev matches multiple files" and both copies were disabled.
  The catalog and library scan now keep one copy per database id + revision:
  self-contained (`Loadable`) beats `IndependentTiming` beats broken, then the
  earlier configured root wins (RynthVX's own library before SynthV folders),
  then directory path. `selected_directory()` uses the same ranking instead of
  failing. Unit tests in `runtime/library.rs`; verified with the machine's
  real `synthesis.json` that Koharu 200.1 resolves to one loadable entry and
  no catalog error.
- **iOS external-disk voicebank folders:** picking a folder outside the app
  (external disk or Files provider) with **Add Folder...** used to run through
  `RynthvxImportPickedURL`, copying the whole tree into `Documents/Imports`.
  Folder picks outside `Documents/` now stay linked in place: `Bridge.m`
  starts the security scope, stores an `NSUserDefaults` bookmark
  (`RynthvxFolderBookmarks`) and keeps the URL open for the process. The
  bridge restores bookmarks at launch and the library resolves them on every
  scan (`rynthvx_ios_resolved_folder_path`), so a drive that remounted at a
  different path is found. A missing folder is reported as "not available -
  reconnect the disk" without breaking other voices; a background watcher
  rescans automatically when it returns and retries voices that failed to
  load. A voice that is already loaded stays in memory (archive bytes are read
  into `Arc<[u8]>`, no mmap) and keeps playing if the disk is unplugged; only
  loading a not-yet-loaded voice from that folder needs the disk. Unit tests
  pass; device verification with an iPad + external disk is pending the next
  CI IPA. Related scan speed fix: catalog scanning no longer calls
  `VoiceInventory::validate_shared_duration` for voices whose local duration
  model is missing; that check loaded the entire bank (100+ MB per voice,
  serialized) to test a shared duration model. Scanning now only checks that
  shared duration files exist; the loader still runs the exact compatibility
  check when the voice is used.
- **Master stub (`48a900b` on `master`):** GitHub only shows the "Run workflow"
  button when the workflow file on the default branch declares
  `workflow_dispatch`, so `master` carries a dispatch-only stub of `ios.yml`;
  choosing `feat/ios-ci-spike` in the Run workflow dropdown runs the real
  workflow from that branch.

### Upstream sync (v1.2.2, `8ac73ef`)

Merged upstream `ada2679..8ac73ef` (25 commits: R3 voicebank settings,
vocoder/score/pitch fixes, instrument drawing tools, settings search,
VST3 editor hosting, self-updater, release automation) in `abfd5bf`.
Resolution notes:

- `native/build.rs` / `native/scripts/build.rs`: took upstream's `-arch`
  flag for macOS cross-builds; kept the iOS guard that skips
  `MACOSX_DEPLOYMENT_TARGET` (the iOS clang wrappers already set the target
  and SDK).
- `src/update`: desktop self-updater is a no-op on iOS (apps are updated by
  reinstalling a sideloaded build), the `Check for Updates` menu item is
  hidden there, and a stub installer `FILE` keeps the module compiling.
- Host `cargo test -p rynthvx --lib`: 206 passed.

### Phase 3 implementation (audio + MIDI; simulator probe in CI)

- **AVAudioSession:** `ios/RynthVX/main.m` sets the `Playback` category
  (audible with the ring/silent switch, allowed in background), requests a
  preferred 48 kHz rate, and activates the session before cpal/CoreMIDI
  initialize. `Info.plist` adds `UIBackgroundModes: audio`. cpal's iOS
  backend observes interruptions and route changes itself and reactivates
  the session after an interruption ends.
- **CoreMIDI:** `midir` 0.11.2 has a CoreMIDI backend for `target_os =
  "ios"`; it is now a normal dependency, `playback/midi.rs`'s disabled-on-
  iOS shims are removed, and the app links `-framework CoreMIDI`. USB-C
  class-compliant and Bluetooth LE-MIDI keyboards appear as CoreMIDI input
  sources; `Refresh MIDI Devices` rescans ports.
- **Probe:** `RYNTHVX_IOS_AUDIO_PROBE=1` (passed via `SIMCTL_CHILD_` from
  `scripts/ios-app-smoke.sh`) runs a headless mode of the shell that lists
  audio hosts/devices/capabilities, creates a CoreMIDI input client, opens
  the default CoreAudio output stream via cpal and counts frames rendered
  for up to 0.5 s, then exits. The smoke script records
  `audio_midi_probe: passed|failed` in `summary.json` and uploads
  `audio-probe.log` (informational until it is proven on CI).
- **Still needs a real iPad via sideload:** audible output, background
  playback, a physical USB/BLE-MIDI keyboard, and interruption behaviour.
  WAV export from the app's UI is blocked on the Phase 4 file dialogs.

### Phase 4 implementation (data layout, pickers, device IPA)

Commits `8fd6d3e`, `d53a251`, `1202220` and `e884d71` implement the Phase 4
pieces that can be built and reviewed off-device. Codemagic build #9 produced an
unsigned arm64 device IPA, but real-device launch exposed the iPadOS 27 UIScene
issue below. (`e884d71` also pumps the iOS dialog run loop in common modes and
routes the recovery-folder action through `platform::open_in_file_manager`.)

- **Visible sandbox layout.** On iOS `install::root()` is the app's
  `Documents` folder, which `UIFileSharingEnabled` +
  `LSSupportsOpeningDocumentsInPlace` already expose in the Files app as
  "On My iPad > RynthVX":
  - `Documents/Voicebanks/` — default voice library (`R3 AI 2/`, `R2 AI/`,
    `R2 AI Flat/` subfolders, same structure as desktop `Library/Voices`),
  - `Documents/Instruments/` — default instrument library,
  - `Documents/Phonemes/` — phoneme tables (`clf-data/`, `clf-data2/`),
  - `Documents/Duration/` — shared `.dnni` duration models,
  - `Documents/rooms.drirpack` — room model pack,
  - `Documents/Scripts/` — app scripts,
  - `Documents/Exports/` — files saved from the app,
  - `Documents/Imports/<uuid>/` — items copied in by the document picker.
  `app_entry::run()` creates the visible folders at startup on iOS. On
  desktop the hidden `Library` layout is unchanged.
- **Native dialogs (`ios/RynthVX/Bridge.m`, `src/dialogs.rs`).** `rfd` has no
  iOS backend; the iOS `FileDialog`/`MessageDialog` shims now call an
  Objective-C bridge: `UIDocumentPickerViewController` for open (single,
  multiple with extension filters) and folder picks, a `UIAlertController`
  name prompt for save dialogs (saved under `Documents/Exports`, or the
  project's existing Documents subfolder), and `UIAlertController` alerts for
  `MessageDialog`. The rfd-style API is synchronous, so the bridge presents
  on the main thread and pumps the main run loop until the completion
  handler fires; calls from a worker thread (the async Open action) are
  forwarded with `dispatch_sync` to the main queue. Picked items are copied
  into `Documents/Imports/<uuid>/` so paths stay valid across launches.
- **Clipboard (`src/os_clipboard.rs`).** `arboard` has no iOS backend; the
  shim now uses `UIPasteboard` through the same bridge (main-thread safe).
- **Device IPA.** `scripts/package-ios-ipa.sh` zips an unsigned iphoneos
  `Payload/RynthVX.app` into `RynthVX-<version>-<build>-unsigned.ipa`.
  `.github/workflows/ios.yml` and `codemagic.yaml` now also build
  `aarch64-apple-ios` Release (`LTO=false`, 16 codegen units, debuginfo off)
  with `scripts/build-ios-app.sh` and upload the `.ipa` artifact
  (`ios-device-ipa` on GitHub Actions, `build/ios-device/*.ipa` on
  Codemagic) for AltStore/SideStore sideloading.
- Host `cargo check -p rynthvx --lib --bins --tests` is clean and
  `cargo test -p rynthvx --lib` passes (206). The iOS-only Rust modules were
  also compiled standalone with rustc.

### iPadOS 27 launch crash and fix (launch/audio verified on device)

- **Observed:** the Codemagic #9 IPA, loaded through LiveContainer on an
  iPad16,1 / iPadOS 27.2.1, died with `EXC_BREAKPOINT` in
  `UIApplicationEvaluateRuntimeIssueForNoSceneLifecycleAdoption`. The earlier
  successful simulator app smoke ran iOS 26.5 and did not cover this assertion.
- **Fix:** `ios/RynthVX/Info.plist` now opts into a single-scene
  `UIApplicationSceneManifest`. A vendored winit 0.30.13, selected through root
  `[patch.crates-io]`, carries only the minimal window-to-`UIWindowScene`
  backport from winit PR #4723 commit `94d6a23c`; see `vendor/winit/PATCHES.md`.
- **Validated off-device:** the plist parses, host check passes, all 206 library
  tests pass, and CI verifies the built app's scene manifest before packaging.
  Commit `b4ae1af` also writes `Documents/ios-startup.log` and mirrors Rust
  panics to `Documents/crash.log` for another device attempt if needed.
- **Verified on device:** the Codemagic #11 IPA opens through LiveContainer,
  audible output works, and the correctly nested Teto bank
  (`R3 AI 2/<UUID>/{201,205}`) is detected and renders.
- **Picker crash and fix (`3d226b8`, CI run 50060743508).** The `7a31372`
  picker-test IPA crashed as soon as a folder picker opened
  (`Documents/crash.log`): `winit iOS bug ... ProcessingRedraws happened
  unexpectedly` in `handle_main_events_cleared`, called from
  `RynthvxPumpRunLoop` inside `drawRect:`. Because the rfd-style bridge is
  synchronous, it pumps a nested run loop while winit is inside a user
  callback (`InUserCallback`); winit's run-loop observers then try to advance
  the state machine re-entrantly. The fix exports
  `rynthvx_winit_ios_set_nested_run_loop_pump(bool)` from the vendored winit
  backend and makes all three control-flow observers return early while
  `Bridge.m` pumps `NSDefaultRunLoopMode` for a UIKit picker/alert; the bridge
  also calls `CFRunLoopWakeUp` afterwards so events queued during the pump are
  processed promptly. Pending device confirmation (`50060743508` on GitHub
  Actions; Codemagic `ios-app-smoke` on the same commit `3d226b8` as a ~20 min
  arm64 cross-check).
- **Upstream v1.2.4 merged (`e4240a1`):** keeps the vendored winit patch, the
  iOS `Documents` layout (adds `Pronunciation Models/`), the static R1 renderer
  path and native dialogs, and adds a public `Track::has_alternate_track_source`
  accessor so `rynthvx-project-check` builds.
- **Display-name library folders (`a1619ec`, Phase 7 step 1):** voice and
  instrument scanners and the model installer accept folders named after the
  product (for example `Voicebanks/R3 AI 2/Kasane Teto AI 2/{201,205}`).
  Identities come from `meta.json` when its `version_name` matches, otherwise
  from the DNNI configuration (vendor + name), with a deterministic folder-name
  fallback; installs are canonicalised to `<id>/<revision>`. The original
  display-name Teto folder scans both revisions as `7618226c-...` with 0
  warnings; all 217 library tests pass.

### Next steps

1. **Native dialogs must be asynchronous on iOS (root cause found).** Device
   logs from `bca77eb` (`Documents/rynthvx-dialogs.log`) showed UIKit starting
   the picker presentation but never completing it and never calling the
   delegate. The egui frame runs inside `drawRect:` (CoreAnimation's commit),
   so a synchronous rfd-style dialog that pumps a nested run loop blocks the
   very frame UIKit needs to finish the transition — no run-loop mode or
   observer patch can avoid that. `App::pick_async` now runs the same bridge on
   a **worker thread**: the bridge forwards to the main queue, presents and
   waits while the main run loop is free, then returns the paths over a channel
   and the continuation runs with `&mut App` on the next update. Converted so
   far: Product Manager **Install…**, voice **Add Folder**, per-version phoneme
   data, Settings > Resources phoneme **+ Add Folder**. The bridge also aborts
   after 15 s if a presentation never completes, so the remaining synchronous
   call sites (export/save paths, other file buttons, message alerts) fail as a
   cancelled dialog instead of freezing. **Remaining:** convert every other
   `FileDialog`/`MessageDialog` call site to the async form (export folder and
   WAV/save dialogs, project open/save, instrument/model pickers, first-run
   setup, appearance import/export, plugin path, MIDI/instrumental import),
   then remove the synchronous iOS shim. The winit nested-pump guards and
   `Documents/rynthvx-dialogs.log` diagnostics stay in place.

   Update: the final mechanism is `App::pick_async` / `App::message_async` on a
   worker thread, presenting immediately on the main queue with **no nested
   run loop** while the worker waits on a `dispatch_semaphore_t`. The logs also
   showed why File > Open hung: `dispatch_sync` to the serial main queue makes a
   following `dispatch_async` presentation impossible. Synchronous main-thread
   pickers are now rejected with a log line instead of hanging. Converted:
   Install…, voice/phoneme/instrument folder picks, room pack, pronunciation
   models add/change, conversion BIN, first-run setup, render destination,
   overwrite alert, MIDI/UST/vocal export, project Save/Save As (including
   save-then-continue), project import destination, audio/MIDI import, theme
   import/export, cache location, pipeline snapshot. Ornament model, voice-lab
   avatar/background, context-import session/JSON, folder Change rows and the
   vocoder/waveform DNNI overrides are converted too, using a global pending
   registry so dialogs can start from UI code that only has a `&mut Ui`. Still
   synchronous (desktop-only features, rejected with a log line on iOS):
   VST/ARA project paths, FFmpeg and rocoflex executables, dev-tool paths in
   Settings > Experiments.
2. **Retest on the iPad through LiveContainer:** native file/folder pickers,
   rendering and audible voice playback, background audio, WAV export,
   clipboard, and a USB/BLE-MIDI keyboard. Keep using the local support files
   in `Documents/Phonemes`, `Documents/Duration`, and
   `Documents/rooms.drirpack`; `Documents/Pronunciation Models` is now also
   created for R2 STD pitch models and pronunciation models.
3. **Phase 7 status:** display-name scanner (`a1619ec`), dry-run canonical
   install planner, verified atomic staged installer, PC companion server/client
   and batch download queue (`def3f4f`), and the iOS "Library Sources" dialog
   (Settings > Resources > Browse PC Library…, plus `rynthvx-companion` CLI) are
   implemented. The dialog supports address/port/pairing-code connection,
   catalog search, installed-state display, per-revision download and
   multi-select batch queue with progress/cancel/retry. Still to do: Bonjour/QR
   pairing and automatic discovery (manual address entry now), rendering product
   icons in the dialog (protocol endpoint exists), an Internet Archive source
   adapter, and integrating the companion source directly into the Product
   Manager source switch. On first connection iOS asks for local-network
   permission (`NSLocalNetworkUsageDescription`).
4. **Install voice packages on device (`.svpk` / `.sfpk`):** the installer
   already existed — `synthesis::install::package` unpacks native `.svpk` and
   `.sfpk` archives (and already-unpacked `info.nofs`/`voice.nofs` folders)
   into the R2 AI or R2 Flat library as `<voice name>/`, and
   `synthesis::install::install` dispatches on those extensions. The only
   trigger was desktop drag & drop onto the Product Manager, which iPadOS does
   not give us. The Product Manager toolbar now also has an **Install…** button
   (native multi-select file picker filtered to `svpk`/`sfpk`, background
   install, automatic rescan, existing result banner). Still to verify on
   device once the picker works: the system picker offering those extensions
   (add explicit package UTIs to `Info.plist` if Files greys them out), and
   installing an unpacked package folder through the same path.
5. Phase 5: touch ergonomics, safe areas, native iPadOS menu-bar integration,
   note-selection commands (Select All Notes, Select All Notes Before/After
   Playhead), note eraser, Apple Pencil double-tap/squeeze shortcuts,
   mouse/trackpad and hardware keyboard support, ARM performance tuning.

## Phases

| Phase | Deliverable | Done when / gate |
|---|---|---|
| **0. CI compile spike** | `cargo check` for `aarch64-apple-ios-sim` and `aarch64-apple-ios` green; desktop-only deps shimmed/gated | Both checks pass and upload logs. No signing involved. |
| **1. Identity & render smoke spike** | Headless test/tool: load a test voicebank from a fixture directory with a context-file / manual identity, run the duration stage and render a short phrase to WAV; verify on an Apple target | Context persists in the iOS sandbox layout and a non-silent WAV is produced. **Go/no-go:** confirms the core works under an iOS-style identity. Automatic session import stays optional. (Identity-sensitivity is not observable on banks whose identity projection weights are zero.) |
| **2. Bootable shell** | Xcode project (ObjC `main.m` launcher, Rust staticlib) with UIKit window, egui-winit + wgpu/Metal rendering; build with `CODE_SIGNING_ALLOWED=NO` for simulator, artifact uploaded | **Done** on arm64 simulator (Codemagic build #8): app launches, stays alive, renders the real editor UI. Safe-area/touch polish remains for Phase 5. |
| **3. Audio** | `cpal` CoreAudio output, `AVAudioSession` category/interruptions/sample-rate glue, background audio (`UIBackgroundModes`), playback + WAV export; CoreMIDI input (USB-C class-compliant and Bluetooth LE-MIDI keyboards, hot-plug enumeration) | A project makes sound on a real device, exports a WAV, and a plugged-in keyboard can play/record notes. Simulator CI cannot validate physical MIDI/audio hardware — verified on a real iPad via sideload. |
| **4. Data & import UX** | Sandbox layout `Documents/Voicebanks/` and `Documents/Instruments/`, Files app visibility (`UIFileSharingEnabled`), document-picker import (`UIDocumentPickerViewController`), pasteboard, context identity import; bundled phoneme/support resources | **Implemented** (`8fd6d3e`, `d53a251`): visible `Documents` layout, native pickers/alerts, UIPasteboard, unsigned device `.ipa` in CI. Launch and audible output are confirmed on iPad, and the corrected Teto bank works. Native-picker crash fix `3d226b8` (pause winit loop observers during nested UIKit run-loop pump) is pending device confirmation. Display-name scanning/import implemented (`a1619ec`): voicebank and instrument folders named by display name recover stable identities from `meta.json` or the DNNI configuration (otherwise a deterministic name-derived id) and install into the canonical `<id>/<revision>` layout; verified against the original `Kasane Teto AI 2/{201,205}` folder (both revisions scanned as `7618226c-...`, 0 warnings). Upstream v1.2.4 merged in `e4240a1`. Bundled Dreamtonics support data follows the provenance caveat below (release assets, not committed). |
| **5. Parity & polish** | Touch piano-roll ergonomics, gestures, safe-area/insets, ARM performance/memory/thermal tuning, file-size trimming; **native iPadOS menu bar**: use UIKit `UIMainMenuSystem`/`UIMenuBuilder` and keyless `UICommand` items to mirror RynthVX's menus, forward commands into the same Rust action dispatcher as the egui menu, and keep enabled/checked state synchronized while egui continues to own keyboard shortcuts (so UIKit cannot consume text-editing shortcuts). On iPad, hide the egui menu bar whenever the native menu is active; retain egui only as a fallback where native menus are unavailable, never showing both; **note-selection commands**: Select All Notes plus Select All Notes Before Playhead and Select All Notes After Playhead in the active piano-roll selection context, with corresponding menu entries/shortcuts; **note eraser**: an eraser mode where tapping/clicking a note deletes it with normal undo history, optionally activated by an Apple Pencil double-tap assignment; **Apple Pencil gestures**: double-tap (Pencil 2+) and squeeze (Pencil Pro) via `UIPencilInteraction`, each assignable to a user-chosen shortcut in settings (e.g. tool switch, erase, undo) through a small native shim forwarding events into the Rust app; **mouse/trackpad & hardware keyboard support**: pointer hover/right-click/scroll-wheel/trackpad pan-and-zoom alongside touch/Pencil, plus full external-keyboard shortcut handling (`Cmd`/`Ctrl` mappings, text editing, transport, arrows/modifiers) without UIKit swallowing shortcuts | Build is usable day-to-day on the user's iPad; the native menu replaces the egui bar without duplication, its actions/state match the shared Rust commands, pencil double-tap/squeeze trigger their configured shortcuts, and mouse/trackpad + hardware keyboard work cleanly on iPad. |
| **6. Distribution** | CI produces unsigned simulator/device build artifacts + GitHub Release packaging; sideload instructions (AltStore/SideStore re-sign with personal Apple ID) | Unsigned device `.ipa` is already produced by CI (added in Phase 4). **Beta published:** prerelease `iOS-beta-release` ("iOS v0.1.0-beta", 2026-12-19) carries `RynthVX-0.1.0-beta-unsigned.ipa`. Opt-in release attach is implemented (manual run with `publish_release`, pending its first run). Remaining: verified sideload instructions. No signing secrets in CI. |
| **7. Library sources & companion downloads** | Small PC companion library server plus an iOS product manager with icons, names, installed state, revision selection, multi-select and batch download queues; selectable local-PC and user-configured Internet Archive sources; verified atomic installation into the app's Documents layout | **In progress:** PC companion server + `rynthvx-companion` CLI, HTTP catalog/file protocol with bearer pairing token, resumable BLAKE3-verified client, background batch queue staging in `Imports/` then atomic canonical install, and the Library Sources dialog (manual address/port/pairing code, search, installed state, per-revision and multi-select download, progress/cancel/retry) are implemented and unit/integration tested (`def3f4f`). Remaining: Bonjour/QR pairing, icon rendering in the dialog, Product Manager source switch, Internet Archive adapter. No third-party library content is bundled or republished by RynthVX. |
| **8. Optional cloud project handoff** | Native Google Drive save/open with least-privilege OAuth, local-first cached projects, resumable sync, revision/conflict detection, and portable project/dependency manifests | Start on desktop, edit on iPad, and reopen on desktop with project data intact; offline and concurrent-edit conflicts never silently overwrite work. |
| **9. Optional assisted cover import (Japanese-first)** | An opt-in song-to-cover workflow: user-supplied source separation, optional dereverb with A/B preview, Japanese vocal-to-notes/lyrics, review, then an instrumental audio track plus an editable vocal track. Models remain external user assets and the base app carries no model payload | A Japanese sample produces aligned instrumental audio and editable notes with romaji/kana lyrics; the user can review each stage, no English/Qwen model is required, unused features incur no model download, and on-device processing either fits the 8 GB iPad without Jetsam or has a working PC-companion fallback |

## Planned library sources, product manager, and PC companion

The preferred first source is a **small companion app running on the user's PC**.
It serves only library roots that the user explicitly shares, over local Wi-Fi by
default. The iOS app discovers/pairs with it (Bonjour/mDNS plus a short pairing
code or QR code), then talks to a local HTTP API rather than requiring a cloud
account. This is faster and more private than transferring hundreds of GB through
a third-party service and avoids depending on Internet Archive metadata quality.

The iOS **Library / Product Manager** will provide a source switch (`This iPad`,
`PC on local network`, `Internet Archive`) and a common catalog UI:

- product icon, display name, vendor, voice/instrument family, languages, and
  installed/available state;
- available revisions with a per-product revision selector (for example Teto
  `201` or `205`), plus multi-select and a combined download queue;
- per-item and overall progress, cancel/retry, Wi-Fi/server error recovery,
  checksum/size verification, and an installed-after-verification state;
- atomic staging in `Documents/Imports` followed by installation into the
  canonical voice/instrument layout, so interrupted downloads never appear as
  usable products;
- optional cleanup of superseded revisions only after explicit user confirmation.

The PC companion will reuse RynthVX's existing catalog/metadata scanner and will
accept both UUID-based and display-name folders. It should expose catalog JSON,
artwork, selected revision files, sizes and hashes rather than mirror the entire
PC drive. Internet Archive support will use a **user-configured collection/item
URL and metadata mapping**, not a hardcoded third-party library. Voicebanks,
instruments, and Dreamtonics support data remain user-supplied; neither the
companion defaults nor the public RynthVX repository will republish them.

Implementation status: (1) display-name metadata scanning and a canonical
install planner shared with desktop are done (`a1619ec`, `def3f4f`),
including the dry-run plan and verified atomic staged installer. (2) First
version of PC companion + local iOS browser and batch queue is done
(`def3f4f` + Library Sources dialog): run
`rynthvx-companion --share <Voices folder> [--share <Instruments folder>]` on
the PC, then on the iPad open Settings > Resources > Library Sources > Browse PC
Library…, enter the printed LAN address/port and pairing code. The server
serves only catalog-listed files and supports byte ranges; the client resumes
partial downloads, verifies size + BLAKE3, and installs atomically from
`Imports/`. Still open for this step: Bonjour/mDNS discovery and QR pairing
(manual address entry for now), displaying product icons in the dialog (the
`/icon` endpoint and catalog `has_icon` are implemented), and moving the
browser into the Product Manager as a source switch. (3) Internet Archive
source adapter using the same catalog/install APIs remains to be implemented.

## Planned Google Drive project handoff (desktop ↔ iPad ↔ desktop)

Add an optional **Save to Google Drive / Open from Google Drive** workflow so a
project can be started on desktop, continued on iPad, and finished on desktop.
Local Documents storage remains the default; no Google account is required for
local work.

- Native OAuth sign-in (`ASWebAuthenticationSession` on iOS, loopback/system
  browser on desktop), least-privilege Drive `drive.file` access, and tokens in
  Keychain / the desktop OS credential store. No OAuth client secret or user
  token is committed.
- A visible user-selected `RynthVX/Projects` Drive folder, recent-project list,
  local caching, explicit sync status, and background/resumable upload/download.
  Every save succeeds locally first; sync failure never loses the project.
- Revision-aware saves using Drive revision/checksum metadata and the last synced
  base revision. Detect when another device changed the file and offer upload as
  a new revision, download the newer version, or keep both as conflict copies;
  never silently overwrite with last-write-wins.
- A portable project package/manifest with relative asset paths plus voice and
  instrument product IDs and revisions. Large voicebanks, instruments, and
  Dreamtonics support data are **not uploaded by default**; missing dependencies
  are shown on arrival and can be installed through the Phase 7 library manager.
  User-owned imported audio/assets may be included with a size/count preview.
- Desktop and iPad use the same project schema and atomic save code. The handoff
  gate is: save on desktop → open/edit/save on iPad → reopen on desktop with all
  notes, automation, settings, assets, and dependencies intact, including an
  offline edit conflict test.

## Planned Japanese-first assisted cover import

Add an optional **Import Song for Cover** workflow for turning a song into an
editable starting point. This is an assisted transcription feature, not a promise
of perfect one-click covers: backing vocals, harmonies, heavy effects and lyric
recognition still require user review. Japanese is the initial target; English
and the multi-gigabyte Qwen3-ASR path are explicitly not required for v1 of this
phase.

Proposed pipeline:

1. Import the song and detect/confirm tempo and timeline alignment.
2. Separate vocals and instrumental using a **user-supplied** Roformer
   checkpoint or a smaller supported ONNX/MDX-Net separator. Start desktop
   validation with the existing UVR CLI and InstVoc Duality model; on device,
   evaluate small ONNX models first and Roformer-to-Core ML/ONNX conversion only
   as a follow-up.
3. Let the user preview the isolated vocal. Optionally run a user-supplied
   dereverb model and A/B compare before choosing which version to transcribe;
   dereverb is never mandatory because its artifacts can worsen recognition.
4. Extract notes with GAME, then transcribe/align Japanese singing with
   **RomajiASR + HubertFA or TiFA**. Support romaji/kana output and optional
   reference lyrics to improve alignment. RMVPE pitch curves and kashi-g2p are
   optional components, not mandatory downloads.
5. Show editable notes, lyrics, tempo and octave for review, then create an
   **instrumental audio track** and a **voice track with notes and lyrics**.
   Keep the original/isolated vocal as an optional muted reference for timing
   and correction. Reuse the existing audio import, tempo analysis, project
   import and extracted-note insertion code for project assembly.

Execution and packaging constraints:

- **No models in the base app or public CI artifacts.** Every separator,
  dereverb, note, ASR, alignment and G2P model is an external user-supplied
  asset, with clear per-model install paths and no mandatory download for users
  who never open this feature. Prefer lazy loading and the PC companion where
  that avoids inflating the base app.
- Prove quality first with the installed desktop UVR + Vocal2Midi headless CLI,
  returning instrumental WAV + USTX/VSQX before attempting native mobile
  inference. Vocal2Midi is Apache-2.0 and GAME/TiFA code is MIT, but model
  weights have separate terms.
- For on-device processing, load one heavy stage at a time and release it before
  the next; use fixed audio chunks, bounded ASR context and FP16/Core ML/ONNX
  execution where validated. Measure memory, thermal throttling and processing
  time on the 8 GB iPad. A working PC-companion route is the fallback if native
  conversion or memory use is impractical.
- Do not require Qwen/English models for Japanese. The initial local model set
  is approximately GAME 187 MiB, RomajiASR 181 MiB and HubertFA 399 MiB;
  RMVPE (345 MiB), kashi-g2p (135 MiB), separator and dereverb are selected
  separately rather than loaded together by default.
- Keep processing local/private. Respect each model's license: the anvuew
  dereverb weights are tagged GPL-3.0, while the InstVoc Duality registry entry
  declares no license, so neither may be bundled or republished without an
  explicit license review and permission.

The first proof-of-concept gate is a desktop-assisted Japanese song converted
into the two-track project. The on-device gate is the same workflow with
stage-by-stage memory measurements, without requiring models the user chose not
to install.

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
| GitHub macOS runner capacity / Xcode version | Medium for iteration speed | `macos-26-intel` is the default after both arm64 labels failed to acquire runners. The workflow selects Xcode 27 when available; Codemagic (free 250 min/month, M2, Xcode 27.0) is an optional native arm64 fallback/cross-check. |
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
