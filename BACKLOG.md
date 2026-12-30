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

### A6. English unsupported in Vocaloid 6 and 7 voicebanks `[ ]`
- Investigate the language/phoneme mapping for V6 and V7 banks.
- See `docs/VOCALOID6_ENGINE.md` and `docs/VOCALOID7_SPIKE.md`.

### A7. V6: "la" does not render `[ ]`
- Exact error (Adachi Rei V6 for VOCALOID): `Note group synthesis failed: VOCALOID6:
  Note 45 ("t"): V6 cannot phonemize "t" in language 0.` The user reports the same
  error for every V6 voicebank and for "la".
- Likely the same root cause as A6 (no English in V6): the lyric is sent to the V6
  G2P as language 0 and the English-style phoneme is rejected.
- Next steps: check which language id 0 maps to in the V6 engine, why the note's
  lyric reaches the G2P as `t`, and whether the V6 phoneme set has an equivalent
  for it. Fix together with A6.

### A8. Cannot scroll in the tracks menu on iOS `[ ]` (ScrollArea fix did not work on device; still cannot scroll)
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
- Possible product improvement: a clearer error message that names the missing
  file and the folder to change.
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

### A13. iOS: bookmark retries flood the log when the external disk is not connected `[ ]` (low priority)
- With the external disk disconnected, the app retries the bookmark about every 2 s.
  Each attempt logs `-2001 "No valid file provider"`, which floods
  `rynthvx-dialogs.log`. The error itself is expected in this case (the user confirmed
  the disk was not connected), so it says nothing about A2.
- Fix: cap the retries or use backoff (for example 2 s, 4 s, 8 s, then stop until the
  user retries or the app returns to the foreground), and show one "disk not connected"
  message instead of repeating the error.
- Log each failure once per backoff step, not on every attempt.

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

### B4. Remove the Node.js project converter completely `[ ]` (blocked by the upstream merge)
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
3. **Voicebank correctness:** A2, A6, A7 once the unclear items are
   confirmed with the user. A5 is done and confirmed on device (recheck after
   the upstream merge).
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
