# RynthVX Backlog

Working rule: when a new fix or feature is requested, it is written here first and
implemented later, in the order planned below. Long-range features stay in
[`PLAN.md`](PLAN.md); this file holds concrete fixes and near-term features and
says where they fit in that plan.

Status: `[ ]` open, `[~]` in progress / awaiting verification, `[x]` done,
`[?]` needs clarification from the user.

## A. Bugs and fixes

### A1. iOS crash when instruments are present `[~]` (highest priority; memory caps implemented, awaiting CI build and device test)
- Happens on iOS when the project has some instruments. No crash log is written.
- Original hypothesis (user's): CPU use too high. DISPROVEN by the Jetsam report
  `JetsamEvent-2026-12-29-175510.ips`: it is a memory kill.
- Jetsam facts: device iPad16,1 (8 GB), iPadOS 27.3.1, process `LiveContainer`
  (the app runs inside it), reason `per-process-limit`, 393,284 pages x 16,384 B
  = about 6.0 GiB resident at the kill, lifetime max almost the same (steady growth).
  Nothing else on the system was large. The user already has Increased Memory
  Limit enabled, so 6 GB is the raised ceiling: no headroom left to unlock.
- Fix must reduce what RynthVX holds. Suspects: duplicate or never-released
  models per instrument, whole files read into RAM instead of memory-mapped,
  intermediate buffers kept for the whole render, caches without eviction
  (`instruments/native/archive_cache.rs`, `instruments/rooms/mod.rs`,
  `instruments/native/optional_performance.rs`, `audio/piano/cache.rs`,
  `instruments/render_cache.rs`).
- Next steps: read those caches for limits; add a per-stage log of memory
  footprint and `os_proc_available_memory` to `Documents/ios-startup.log`; see A4
  (caching) because uncached renders probably make it worse.
- Still needed from the user: which instruments and how many were loaded.
- Related to PLAN.md Phase 5 ("ARM performance/memory/thermal tuning").
- This is a different crash from the model-clock fix in A9.
- Analysis of the user's project `Carol of the Bells (Orchestra + Choir).rvp`
  (10 tracks, 11 library entries, 11 note groups, 59 to 316 notes each):
  - Instruments used: 5 distinct orchestral archives (Flute 1 on 2 tracks, Violin 2,
    Violin 3, Viola 2, Cello 2), each a single `.dnni` of about 129 to 131 MiB
    (about 645 MiB on disk), plus Choir Voices #1 on 4 tracks (Soprano, Alto, Tenor,
    Bass), main model about 118 MiB plus duration model about 9 MiB. The 19 archives
    in the `instruments` folder are mostly unused by this project.
  - Stems per track: orchestra 2 to 5, choir 10 to 16 (48 stems on the four choir
    tracks alone, so the choir tracks are the heaviest renders).
  - Rough weights: about 0.8 GiB on disk. If f16 weights are expanded to f32 in
    `native/program.rs`, that is about 1.5 GiB resident, if the choir bank is shared by
    the 4 tracks and not loaded 4 times. Models alone do not explain 6 GiB, so the
    rest is probably render buffers, stems and caches. This is an estimate, not a
    measurement; the per-stage memory log is what will confirm it.
  - Things to check in this project: is the choir bank loaded once or four times, are
    stems of all tracks alive at the same time, and does the render cache hold all
    of them (see A4).
  - Note: the 8 GB figure for the iPad comes from the device identifier (iPad16,1) in
    the Jetsam report, not from the user.
- Findings from `ios-startup.log` (12 lines):
  - `.dnni` `20bbcfe6...` was opened with 5153 MiB available; `7eae4e92...` was
    opened 8.3 s later with 2995 MiB available. That is a drop of about 2.1 GiB
    in 8.3 s from loading instruments alone. The log then ends with no panic, which
    is consistent with a Jetsam kill. No choir bank appears in this log.
  - Conclusion: instrument loading by itself can exhaust memory, before any render.
  - Proposed fix: load instruments one at a time and release (or memory-map) the
    previous data; log memory after each load phase; warn or refuse to load when
    available memory is too low.

### A2. iOS: flat voicebanks fail with a missing duration model `[ ]`
- On iOS, every flat voicebank fails with the error `Selected Flat duration model is
  missing.` The user confirmed it is the same for every flat bank, so this is not
  specific to the external disk (earlier notes assumed local banks loaded fine; that
  is not confirmed).
- Upstream `28f909f` (Flat loading fix) may supersede this; recheck after the merge.
- Likely cause: the Flat duration model is not found on iOS at all, for local and
  external banks alike. Suspects: the shared duration model lookup (`.dnni` in
  `Documents/Duration`) not being present or not resolved on iOS, or the model
  selection step that picks the duration model for a Flat bank.
- Next steps: grep the error string to find where it is raised; log the duration
  model search paths and the selected model id on iOS; test again after the
  upstream merge (`28f909f` Flat loading fix, `f5d431c` duration model selection)
  before writing a separate fix.

### A3. Install voicebank still does not work `[x]` (root cause fixed; confirmed working on device)
- Product Manager **Install...** (`.svpk` / `.sfpk`) failed with
  `<file> is not a valid package archive`, even for valid packages.
- Root cause: `.sfpk` installers (Hatsune Miku AI v209, Adachi Rei v110,
  KAITO v200, V flower v200) contain ZIP64 end-of-central-directory records and
  a locator between the central directory and the classic EOCD, with the
  classic fields still valid 32-bit values. `install/zip.rs` computed the SVPK
  prefix as `EOCD - directory_size - directory_offset`, so it counted the
  76-byte ZIP64 trailer as a prefix and read the directory 76 bytes too late.
- Fix in `synthesis/install/zip.rs`: detect and skip ZIP64 EOCD records,
  locator and optional digital signature before computing the prefix; use the
  ZIP64 directory fields when the record is present (so real ZIP64 archives
  also work). Added unit test `opens_archives_with_or_without_zip64_end_records`.
- Verified on desktop: all four `.sfpk` files now open, extract, parse config
  and scan as one Loadable `flat:` SV1 entry with no warnings. Device test:
  installs and works on iPad (confirmed by user).

### A4. Instrument render seems not cached `[~]` (render cache byte budget implemented, awaiting device test)
- Instrument audio seems to be re-rendered instead of reused. Investigate the
  render cache keys for instrument tracks; likely a big contributor to A1.

### A5. V6: words ending in "ou" are pronounced "uu" `[x]` (G2P fixed; confirmed working on device)
- Example: "keshou" (keshoo) is pronounced "keshuu". Other words ending in "ou"
  behave the same way.
- Cause: the vendored V6 G2P parsed "ou" as the morae "o" + "u" and mapped that
  to model phonemes `o` then `u`; the model sings the trailing `u`, heard as
  "uu". Kana "けしょう" took the same path (`S o` + `M`).
- Fix in `native/freeloid/engines/v6/src/g2p.rs`: after mora parsing, a bare
  `M` (u) or `o` immediately after an `o` vowel becomes `-`, the same held-vowel
  token as "ー", so `keshou` → `k e S o -` and `shoujo` → `S o - dZ o`.
  `oo`/`おお` is handled the same way.
- Unit test `japanese_long_o_from_ou_and_oo_is_an_extension` passes; all 14
  `freeloid-engine-v6` library tests pass.
- Note: this covers the word/phrase inside one lyric (e.g. "keshou" or
  "けしょう"). If the word is split as separate note lyrics `ke` / `sho` / `u`,
  the standalone `u` note still maps to `u`; confirm on device whether that
  split needs special handling.

### A6. English unsupported in Vocaloid 6 and 7 voicebanks `[x]` (verified on device)
- Cause: V6/V7 voices declared a single language via `VoiceConfiguration::standard()` (`src/synthesis/voice/config.rs`), so English was never offered. The engines (`engine/standard/v6.rs`, `v7.rs`) already accept language ids 0 JA, 1 EN, 4 ZH.
- Fix (done):
  - V6: `VoiceBank::language_ids()` (`native/freeloid/engines/v6/src/lib.rs`) reads the package `Languages` bitmask; `set_supported_languages()` (`config.rs`) uses the first as default; `voice/vocaloid6.rs` `describe()` declares all package languages. English G2P is `freeloid-g2p`.
  - V7: `voice/vocaloid7.rs` `describe()` declares `["japanese","english","mandarin"]`. This assumes every V7 voice supports JA/EN/ZH (no manifest languages field exists). V7 English also needs the user's own `G2PAManager_ENG.dll` (optional setting, from `C:\Program Files\VOCALOID7\Editor\`; never bundle or commit it).
  - `cargo check --lib` passes; `cargo test`: 10 passed, 0 failed. No V7 tests assert languages.
  - Miku V6 English "la" sounding like "lao": not an engine bug. The user confirmed the
    real VOCALOID6 editor renders the same thing on Miku, so it is the voicebank's own
    pronunciation (Adachi V6 and V7 render "la" normally in RynthVX). Ruled out along the
    way: vtmg timing condition (all 5 of Miku's conditions sound the same), phoneme tables,
    consonant weights, and Miku's `miku_eng` timbre row 8 (near-silent in the model).
    A brief change applying VOCALOID7's long-phoneme position squeeze to V6
    `score_features.rs::frame_rows` was reverted: it is a V7 behaviour, was not audible
    to the user, and V6 should stay faithful to the real VOCALOID6 editor.
- UI: the voice language picker (`src/ui/voice_library/language.rs`) lists `singing_languages()`, so the new languages appear automatically.
- Verified on device: the user picked English on V6 and V7 and sang an English lyric. Adachi V6 "la" renders normally, V7 English renders normally (with the ENG dll), Miku V6 "la" sounds like "lao" in the real VOCALOID6 editor too (voicebank, not the engine). The language picker lists English automatically. Not separately exercised: a V7 voice without English failing cleanly (defensive path only).
- See `docs/VOCALOID6_ENGINE.md` and `docs/VOCALOID7_SPIKE.md`.

### A7. V6: "la" does not render `[~]` ("la" and lone consonants implemented, awaiting device check)
- Exact error (Adachi Rei V6 for VOCALOID): `Note group synthesis failed: VOCALOID6:
  Note 45 ("t"): V6 cannot phonemize "t" in language 0.` The user reports the same
  error for every V6 voicebank and for "la".
- Likely the same root cause as A6 (no English in V6): the lyric is sent to the V6
  G2P as language 0 and the English-style phoneme is rejected.
- Findings: the V6 `ROMAJI` table has no "la" and no lone "t"; a non-blank phoneme
  hint bypasses the table. V7 already mapped `l` to `r` before a/i/u/e/o/y for ASCII
  lyrics (`normalize_ja_lyric` in `standard/v7.rs`).
- Fix (done): `standard/v6.rs` now has the same `normalize_ja_lyric` (language 0,
  empty phoneme hint), so "la" becomes "ra". Unit-tested
  (`continuation_lyrics_become_engine_plus_notes`).
- Lone "t" (decided with the user: silent skip): in language 0 with no phoneme hint,
  a single ASCII consonant other than m/n/r is rendered as a rest (`R`) in both
  `standard/v6.rs` and `standard/v7.rs` instead of failing (V6) or showing no phones
  (V7). Proper English pronunciation stays with A6.
- Verify on device: "la" and "t" on a V6 bank and on a V7 bank.

### A8. Cannot scroll in the tracks menu on iOS `[~]` (second fix applied; awaiting device verification)
- "Really annoying." Touch scrolling is blocked in the tracks menu.
- Cause: egui popups have no built-in scrolling or clipping (egui 0.36.2), so
  the track header menu overflowed off short screens and could not be dragged.
- Fix in `ui/track_header/menu.rs`: wrap the menu contents in a vertical
  `ScrollArea` capped to the screen height minus a small margin. The native
  iOS 26+ menus and the Go to Track / Set Voice menus already scrolled.
- Device result: this did not fix it; the track menu still cannot be scrolled
  on the iPad. Next: find out whether the touch drag is captured by the popup
  or the menu item widgets (drag sense on buttons), whether the `ScrollArea`
  is actually bounded, and consider scroll-by-drag settings or a native menu.
- Second fix (hypothesis, unverified on device): egui's default drag-scroll is
  `DragScroll::OnTouch`, which only works when egui reports a touch screen, and the
  iOS touch shim may not set it. In `ui/track_header/menu.rs` the `ScrollArea` now
  uses `scroll_source(ScrollSource { drag: DragScroll::Always, .. })`, so dragging
  scrolls regardless of the touch-screen flag. `cargo check --lib` passes.
- Verify on device: open the tracks menu on a short screen and drag to scroll. If
  it still fails, next step is checking `has_touch_screen` in `ui/ios_input.rs` and
  whether menu item widgets swallow the drag, or using a native menu.

### A9. Cached syllable partition changed the model clock `[x]` (fixed; confirmed working on device)
- Root cause: in `synthesis/stages/f0/frontend/gap_parts.rs`, adding the gap
  part rebuilt a word from the first note's duration. A dispersed unison
  timeline gives each multi-syllable note entry its own duration, so the new
  gap+2-syllable partition used only the first entry's clock and failed the
  model-clock check (e.g. old 24 frames vs new 15).
- Fix: sum the old base frames (without `appended_durations`) and rebuild the
  synthetic word from that total; keep each syllable's `appended_durations` on
  its own part and leave none on the new gap part. The original floating
  duration is kept when it already has the same whole-frame total, so
  half-frame gap boundaries stay unchanged.
- Unit tests `gap_word_keeps_clock_with_appended_durations` and
  `gap_word_keeps_clock_with_dispersed_syllable_durations` pass; all 7
  `gap_parts` tests pass.
- Verified with the real `Carol of the Bells (Orchestra + Choir).rvp` and
  Choir Voices #1 `205` + `clf-data2`, 4 stems: every owner/member prepares
  with `prepare=None pitch=None` (no clock mismatches), and the real engine
  passed Duration and Pitch and reached Timbre without the clock error (debug
  stop at Timbre). Device test still pending.

### A10. Choir Voices #1 `202` fails while `205` works `[~]`
- Cause found: 202 (<204b1) uses `PhonemeFormat::Original`, which needs
  `{phone_set}-phones.txt` or `{phone_set}.txt`. Those exist in `clf-data` but not
  in `clf-data2`.
- Fix for the user: point the "R3 AI 2 (<204b1)" phoneme data folder at `clf-data`
  (`synthesis/settings/phoneme_data.rs`). `--phone-routing` on 202 with `clf-data`
  already succeeded.
- Done: `load_original()` in `src/model/phoneme_catalog.rs` now reports
  "Missing phoneme tables (e.g. japanese-romaji-phones.txt) in {folder}" and
  hints at `clf-data`. `cargo check --lib` passes; not yet seen in the app.
- Korean stays unsupported in 202.

### A11. Splitting/pronunciation differs between old (2 parts) and rebuilt (3 parts) `[x]` (not a bug; closed by user, no action)
- Unreproduced hypothesis: `ll`/coda counted as a nucleus in 205 may add a cut.
  See `score/lyrics/mod.rs:307`, `score/model_phones.rs`, `score/pronunciation.rs`
  and `stages/f0/partition.rs`.
- Needs the exact lyric and bank to reproduce.

### A12. Japanese text shows as boxes on iOS `[x]` (CoreText fallback; confirmed working on device)
- Display only; audio is fine. The font fallback on iOS uses egui's embedded faces
  (see Phase 2 notes), which have no CJK glyphs.
- Fix: `Bridge.m` gains `rynthvx_ios_cjk_font_info()`, which asks CoreText for an
  installed Japanese font (Hiragino Sans, Hiragino Kaku Gothic ProN, then
  Hiragino Sans GB / PingFang SC / STHeiti) and checks kana+kanji coverage. It
  returns the font file path and PostScript name.
- `ui/theme/fonts/ios.rs` reads that file and uses `skrifa` (the font reader
  egui already compiles in) to find the collection face index for the
  PostScript name, falling back to the first face that covers
  `あ漢アー`. The face is added as a `Chinese` fallback after the embedded
  proportional/monospace faces; no font file is bundled. `ios/project.yml`
  links `CoreText`.
- `ui/theme/fonts/cjk.rs` holds the face lookup and desktop unit tests against
  real `.ttc` collections (Yu Gothic, Microsoft YaHei); both pass.

### A13. iOS: bookmark retries flood the log when the external disk is not connected `[~]` (low priority; implemented, awaiting device test)
- With the external disk disconnected, the app retries the bookmark about every 2 s.
  Each attempt logs `-2001 "No valid file provider"`, which floods
  `rynthvx-dialogs.log`. The error itself is expected in this case (the user confirmed
  the disk was not connected), so it says nothing about A2.
- Fix: cap the retries or use backoff (for example 2 s, 4 s, 8 s, then stop until the
  user retries or the app returns to the foreground), and show one "disk not connected"
  message instead of repeating the error.
- Log each failure once per backoff step, not on every attempt.
- Implemented:
  - `MissingWatch::watch` now backs off 2 s, 4 s, 8 s and then stops (this also
    applies on desktop).
  - `ios/RynthVX/Bridge.m` logs a failing bookmark path once until it recovers.
    This is Objective-C and could not be built here; the iOS CI run will check it.
  - `Runtime::resume_after_foreground` (called from `runtime.rs` when the window
    regains focus) refreshes the catalog and restarts the watch if a folder is
    still missing, or came back while the watch had given up. The user can also
    retry with the voice refresh action.
- Not tested on a device with the disk unplugged.

### A14. iOS CI build failed after the v1.5.0 merge `[x]` (fixed; iOS CI run 52955398520 passed all build and simulator steps)
- The first iOS CI run on `merge/upstream-1.5.0` (run 52882730232) failed to
  compile. All 48 errors came from four things:
  - `anyhow`, `roxmltree` and `serde-saphyr` were moved into the
    `not(target_os = "ios")` dependency table by the merge, but the new native
    project converter (`project_import/*`) uses them on iOS too. Moved back to
    the normal dependencies.
  - `ui/extract_notes.rs` called `rfd::FileDialog` directly; `rfd` has no iOS
    backend. It now uses the shared `native_dialogs::pick_async` picker.
  - `update::plugin::in_use()` had no iOS implementation (only Windows, Linux,
    macOS). Added an iOS fallback returning `Ok(false)` (no VST3/ARA host).
  - `ui/theme/fonts.rs` applied `?` to `native::load(fonts)`, which returns the
    installed face names. It now inserts those names at the front of the
    Proportional/Monospace fallback chains (what the desktop helper did).
- Verified by CI on `merge/upstream-1.5.0`: ios-check steps 7-15 (simulator
  check, synth, identity selftest, smoke test, app shell build and launch in
  Simulator) succeeded, ios-device (unsigned Release device app, IPA upload)
  succeeded, and the Windows build succeeded.

## B. Features

### B1. Visible undo/redo buttons `[x]` (buttons in the transport bar; confirmed working on device)
- Put Undo and Redo as buttons in the main UI instead of only in a menu
  (touch-friendly, no keyboard on iPad). Enabled state follows the editor history.
- Implemented in `ui/transport.rs`: two icon buttons (new `undo.svg` /
  `redo.svg` icons) at the left end of the transport cluster, enabled from
  `editor.can_undo()` / `can_redo()`. The Undo tooltip includes the next undo
  action name. `IconButton` now accepts owned tooltip labels.
- Phase 5 (touch ergonomics). Device layout check pending (the cluster is
  about 70 points wider; still fits iPad portrait width).

### B2. Pins/bookmarks in different colors `[ ]`
- A button adds bookmark-like pins on the timeline, each with a chosen color.
- Needs: project schema field, timeline drawing, jump-to-pin, color picker, and
  desktop/iOS parity. Pin data must stay portable for PLAN.md Phase 8 and 10.

### B3. Import `.m4a` as an audio track `[ ]`
- Extend audio import to `.m4a` (AAC). On iOS this can use AVFoundation to decode.
  On desktop it needs a decoder crate (for example symphonia, license check).
- Add the extension to the picker filters and to `Info.plist` UTIs.

### B4. Remove the Node.js project converter completely `[~]` (upstream merge done on `merge/upstream-1.5.0`; native converter in place, leftovers pending)
- The Node converter is much slower than the native Rust one. Goal: no `node`
  dependency for project import or vocal export.
- Today (this branch) native Rust only reads `.vprx`, `.ust`, `.ustx`. Everything
  else (`vsqx vpr vsq mid ccs xml musicxml mxl s5p dv ppsf tssln ufdata ixp tlp
  tlpx zip`, legacy `svp`) and archive audio extraction go through Node.
  Vocal export uses Node for every format except `tlp`, `tlpx`, `ufdata`.
- Blocked: upstream commit `19b5512` already replaces Node with a native
  converter. Do the upstream merge first (`merge/upstream-1.5.0`, conflicts in
  `project_import.rs` and `project_import/native.rs`), then check which formats
  and exports the native converter still lacks.
- Then delete: `assets/project-import.mjs`, `assets/musicxml/*.mjs`,
  `assets/project-import-NOTICE.md`, `tools/project-import/node_modules`,
  `converter()`/`helper()` in `src/project_import.rs`, and the Node error strings
  in `assets/locales/catalogue.json` (keep the FFmpeg "Audio Converter" and
  `.dnni` "node" strings). Update callers: `src/app/project_import.rs`,
  `src/bin/rynthvx-project-check.rs`, `src/app/export.rs`, `vocals::FORMATS`
  users in `ui/chrome/file.rs` and `ios_menu.rs`.
- Test each import and export format with a sample file before deleting. Any
  format still missing natively gets a native writer or is dropped on purpose.
- Progress: `merge/upstream-1.5.0` merged upstream v1.5.0 (`c989fe7`), which
  removed `assets/project-import.mjs` and `assets/musicxml/*.mjs` and switched
  project import to the pure-Rust converter. Our `.vprx` reader moved to
  `src/project_import/vprx.rs`. Remaining: delete `tools/project-import/node_modules`
  and the Node error strings in `assets/locales/catalogue.json`; check every
  import/export format with a sample file.

### B5. Editor UX batch from SV2 comparison `[~]` (implemented on `merge/upstream-1.5.0`, not yet run in the app)
- Pause stops in place by default; the Stop button still returns to the start.
  `return_on_pause` default changed to `false` in `Transport` and `Preferences`;
  an old saved preference can still override it.
- Note right-click menu gains a Reset submenu: Reset Phonemes, Reset Pitch, Reset
  Timing and Phonemes, Reset Detuned Notes, with the same enable rules as the
  Edit menu (`ui/piano/context_menu.rs`, `chrome::edit` helpers widened to
  `pub(crate)`).
- Note Thickness slider (50–100% of the row, default 88%) in editor settings;
  applied through `group_geometry::note_inset` to note rectangles, hit-testing
  and the recording preview.
- Piano Key Radius slider (0–8 px, default 2) in editor settings; rounds the
  right-hand corners of white and black keys.
- Equalizer spectrum and compressor input curve plus gain-reduction line use the
  track colour (including custom track colours); the draggable compressor
  threshold stays grey/white.
- Room effect shows one smaller dot per unison singer around the main dot; only
  the main dot is draggable and the group moves with it. Layout is a grid guess,
  not SV2's actual seating.

### B6. SV2-style look: lighter typography and section headers `[~]` (implemented on `merge/upstream-1.5.0`, not yet seen in the app)
- User finds SV2's UI more modern: lighter font weight, softer surfaces, small
  uppercase headings.
- Finding from sampling the two screenshots (`Pictures\Screenshots`,
  `Screenshot 2026-12-30 235918.png` = SV2, `Screenshot 2026-12-31 000258.png`
  = RynthVX): the palettes are practically identical. SV2 panels `#2D2B2E`,
  canvas rows `#272628`/`#1F1E20`, white keys `#92909A`, track/note green
  `#699133`/`#7DB235` are the existing `Default` palette. No new palette preset
  is needed (`SV2.rvtheme` was made, then removed after sampling).
- The visible differences are typography and casing:
  - SV2 interface text is Noto Sans; RynthVX on Windows used YaHei (`Primary`).
    `ui/theme/fonts.rs` now puts SV2's `NotoSansCJKjp-Regular.otf` (`NativeNoto`,
    loaded only when the user already has it) ahead of the system face; falls
    back to the previous chain when it is absent.
  - Headings (`SectionTitle` / `Transport`) use the regular face instead of
    `PrimaryBold` (YaHei Bold on Windows) on every theme.
  - Panel headers (`Arrangement`, `Piano Roll`, `Voice`, `Language`, `Unison`,
    instrument sections) now draw through `theme::section_heading`: uppercase,
    12 pt, +0.8 px letter spacing. CJK titles are unaffected by uppercasing.
  - Right rail (side menu): the selected panel icon is now drawn in the track
    accent colour (custom track colour if set) with no grey highlight box, and
    no hover plate while selected (`IconButton::flat_selected`, applied in
    `ui/tool_rail.rs` including Voice Lab). Unselected rail icons are unchanged.
    The icon glyphs themselves were not redrawn.
  - `CONTROL_RADIUS` raised from 3 to 5 (buttons, dropdowns, fields, toggle
    groups, rail buttons, first-run controls, piano toolbar pills, lane header
    pills) to match SV2's softer rounded controls.
- Still different from SV2 if the user wants more: uppercase headers are
  English-only. Correction from the user: SV2's coloured green block in the
  arrangement is a note group, not a coloured track row, and RynthVX already
  colours note groups the same way; nothing to change there.

### B7. External effects in the Effects area `[ ]` (deferred at user's request)
- User asked for external effects in the FX menu. RynthVX has no third-party
  effect hosting; the Effects panel only edits the built-in chain (Room,
  Equalizer, Compressor, Reverb) stored in `fxParams`, and there is no top-level
  FX menu. A VST3/CLAP-style host would be a large separate feature. The user
  chose to leave it out for now.

### B8. Notes and grid lines matched to SV2 `[~]` (implemented on `merge/upstream-1.5.0`, not yet seen in the app)
- User feedback after seeing the new UI: notes are still too thin; grey beat
  lines and dark-grey subdivision lines should have the same thickness; note
  corners should be rounder like SV2.
- Measured on `Screenshot 2026-12-30 235918.png` (SV2) vs
  `Screenshot 2026-12-31 115537.png` (RynthVX):
  - SV2 notes fill the whole 36 px row (green 764-799); RynthVX notes were 88%
    of the row. `DEFAULT_NOTE_THICKNESS` is now `1.0` (slider default 100%); a
    saved `note_thickness` of 0.88 from the first build with the slider is
    migrated to 1.0 on load. The slider range is unchanged (50-100%).
  - SV2 corners are about 6 px on a 36 px note. `group_geometry::note_corner_radius`
    returns `height / 6` clamped to 2-8 px, used by the normal note painter and
    the instrument (slur/tie-aware) note painter. Rap notes keep their fully
    rounded pill shape; slur/tie corners still override per corner.
  - SV2 draws beat lines (`#3C3A3D`/`#555357`) and subdivision lines at 2 px
    physical each; RynthVX subdivisions were 0.75 pt and rendered as a blurrier
    3 px line next to 1.0 pt beats. `timeline::drawing::grid` now uses
    `Stroke::new(1.0, ...)` for both bar/beat and subdivision lines.
- Follow-up from the user after trying the 100% default: "100% is still not
  enough (or at least the 100% of the previous build)". At 100% the note already
  fills its row, so the remaining difference was the row height itself:
  RynthVX's default vertical zoom was the minimum, `DEFAULT_ROW_HEIGHT = 18`
  logical px (27 physical px in the 1920x1080 screenshot at 1.5x), while SV2's
  default rows/notes measure 36 physical px (24 logical px). `DEFAULT_ROW_HEIGHT`
  is now 24 logical px (zoom level 4 on the vertical zoom control); the minimum
  stays 18 px for zooming out, and double-clicking the zoom control resets to
  the new default instead of level 1. Thickness stays capped at 100% (the full
  row) because notes taller than a row would overlap neighbouring pitches,
  unlike SV2.

### B9. Room Sound unison dots overlap `[x]` (verified on Windows, commit `4d6ccbd`)
- User screenshot: the unison markers in the Room Sound diagram piled up into
  one blob (one large dot with a ring plus smaller dots stacked on it), while
  SV2 shows four equal dots in a horizontal row.
- Cause: the first implementation drew `count` small dots on a square-ish grid
  (2x2 for four singers) scaled by metres-per-pixel, on top of the big 6 px
  centre dot, so everything overlapped.
- Fix (`ui/instruments/effects/room/view.rs`, `synthesis/unison.rs::seat_offsets`):
  one equal 4 px dot per singer (3.5 px for non-selected tracks), laid out with
  the voice panel's seating diagram: one horizontal row up to 8 singers at
  `spacing * 16 px / 0.7` per step, choir rows from 9 up at 18 px row spacing,
  and cropped unison sections (`full_size`/`center`) keeping their seats inside
  the full choir rows. The big centre dot and selection ring stay only for a
  single singer; a unison group has no extra centre dot. The whole group is
  clamped as one unit at room edges (per-dot clamping would bunch dots at the
  border) and the drag target covers the whole row.

### B10. Custom track color `[x]` (verified on Windows, commit `4d6ccbd`)
- User asked whether custom track colors exist: the track menu only offered the
  fixed 12-swatch palette under "Track Color" (bottom of the track header
  right-click menu), no way to pick any other colour.
- Add a "Custom Color" submenu after the palette swatches with a full HSV/RGB
  picker (`egui::widgets::color_picker`). Dragging the picker previews the new
  colour on the track live and leaves a single "Change Track Color" undo entry
  when released (`Editor::preview_track_color` / `finish_track_color`); typed
  values commit immediately. Palette clicks still apply and close the menu.

### B11. Make SV2 rendering better `[ ]`
- Improve the quality of SV2 (Synthesizer V Studio 2) voicebank rendering in RynthVX.
- Symptom (reported): the pitch sometimes sounds wrong, and worse than real SV2. It shows
  up mainly on short notes, and on notes that sit a little distant from each other
  (small gaps / larger pitch jumps between neighbouring notes). Real SV2 renders these
  better.
- Likely areas to look at: pitch curve generation and transitions between notes, handling
  of short notes, and gaps between notes (compare against how SV2 builds its pitch
  trajectory).
- Still needed to start: which voicebanks show it, and a sample project plus the real SV2
  render of the same notes to compare against. Other aspects (timbre, timing,
  pronunciation, vibrato, unison/choir, speed) have not been reported as problems.

### B12. GPU rendering `[ ]`
- Scope (clarified): GPU-accelerated voice synthesis, meaning model inference for
  SV1/SV2/V6 banks and possibly instrument rendering. The UI is already drawn on the GPU
  (egui), so UI drawing is out of scope.
- Still to clarify: which targets matter (Windows, iPad/Metal) and which GPUs; whether
  the goal is faster renders, real-time playback, or both.
- Related: A1 (iOS memory limit) and A4 (render cache), since GPU inference changes
  where model weights live and how much memory is used.

### B13. AUv3 support `[ ]`
- Add an AUv3 (Audio Unit v3) version of RynthVX. `PLAN.md` (line 829) and
  `docs/IOS_PORT_PLAN.md` (line 151) currently list it only as "a separate later
  project", because VST3 / ARA do not exist on iOS.
- Scope still to clarify: RynthVX as an AUv3 plugin hosted inside a DAW on iPad
  (for example AUM, GarageBand, Logic for iPad, Cubasis), as an instrument, as an
  effect, or both; and whether macOS AU should come too.
- Things to look at: an app extension target in `ios/project.yml`, the audio-unit
  render callback with a real-time-safe path (no allocation or locks, and the synthesis
  engines render offline today), host tempo/transport sync and MIDI input, state save
  and restore inside the host project, and the extension memory limit, which is much
  lower than the app's (see A1).
- Related: A1 (iOS memory), A4 (render cache), B7 (external effects; that is hosting
  plugins, this is being a plugin).

## C. Features already in PLAN.md (not yet done)

| Item | PLAN.md section | State |
|---|---|---|
| Device validation of mouse/trackpad, hardware keyboard, pencil, eraser, selection commands | Phase 5 | pending on device |
| Trackpad pinch (needs a trackpad to test) | Phase 5 | untested |
| Piano-roll toolbar position Bottom | Phase 5 | not device-tested |
| External-disk voicebank folders | Phase 4 | pending next IPA |
| Remaining synchronous dialogs (VST/ARA, FFmpeg, rocoflex, dev paths) | Next steps 1 | desktop-only, rejected on iOS |
| Bonjour/QR pairing, icons in dialog, Product Manager source switch, Internet Archive adapter | Phase 7 | in progress |
| Verified sideload instructions | Phase 6 | open |
| Google Drive project handoff | Phase 8 | planned |
| Japanese-first assisted cover import | Phase 9 | planned |
| `.ustx` / `.vprx` import and export | Phase 10 | planned |

## D. Suggested order

1. **Stability first:** A1 with A4 (crash plus instrument render cache), since a
   crash blocks everything else on iOS.
2. **Usability blockers on iOS:** A8 (track menu scroll, still open). A3, A12
   and B1 are done and confirmed on device.
3. **Voicebank correctness:** A2, A7 once the unclear items are
   confirmed with the user. A5 and A6 are done and confirmed on device (recheck
   A5 after the upstream merge).
4. **Small features:** B3 (`.m4a`), B2 (pins).
5. **Verification of what is already done:** A10, and the device checks in C.
   A9 is done and confirmed on device.
6. **Upstream merge, then B4:** merge `upstream/master` after the iPad checks,
   then remove the Node converter (B4).
7. **Larger PLAN.md phases:** 7, then 10 and 8, then 9.

## E. Questions for the user

- A1: which instruments (names and how many) were loaded in the project when the
  iPad crashed? (The per-stage memory log in the next build will also show this.)
- A2: answered (`Selected Flat duration model is missing.`, every flat bank).
- A7: answered (`V6 cannot phonemize "t" in language 0.`, every V6 bank).
- A11: closed by the user (not a bug, no action needed).
- A3: resolved (ZIP64 `.sfpk` archive handling). No error text needed anymore.
