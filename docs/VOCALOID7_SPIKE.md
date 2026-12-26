# VOCALOID7 / CeVIO voicebank support — research findings

Date: 2026-12-24. Branch: `feat/ios-ci-spike` (based on `b54a106`).
Sources studied: `paneiol/OpenUTAU-Plus-Plus` backend docs (`VOCALOID_BACKEND.md`,
`CEVIO_BACKEND.md`, `VOCALOID7_BACKEND.md`) and the local archive
`C:\Users\Utente\Downloads\OpenV7.zip` (extracted to a temp folder, zip untouched).
Real banks inspected read-only: `C:\Program Files\Common Files\VOCALOID7\VoiceBank`.

## Verdict

- **VOCALOID3/4/5 and CeVIO AI are not portable.** Their OpenUTAU++ backends drive
  closed Windows engines (`VOCALOID6Plugin.dll`, `CeVIO.Song.dll`) by .NET reflection
  in an out-of-process host. An iPad cannot run those and they cannot be reimplemented
  from this code.
- **VOCALOID7 is feasible.** `OpenV7` is a standalone C++20 reimplementation of the
  V7 pipeline. It uses only the C++ standard library, compiles without Windows-only
  engine code, and reads the user's own `.vmanifest` / `.vtb2` / `.vpit` + shared
  `VOCALOID7.vtmg`.
- **Older VOCALOID banks are not handled by OpenV7.** The manifest parser accepts only
  `vocaloid/7/voice-bank-manifest.v1`; the README lists VOCALOID6 and older model types
  as unsupported. V3/V4/V5 banks are a different concatenative engine (`.ddb`/`.ddi`
  samples), a separate large project.
- **Local proof of concept passed on Windows:** a debug/release CLI build of the zip
  rendered every one of the five installed V7 banks (Japanese lyrics) and English
  lyrics (with the user's `G2PAManager_ENG.dll`) to non-silent 44.1 kHz float WAV,
  at 3.9-4.8x real time on a 4-core laptop CPU. Details below.
- **One blocking bug found and fixed in the temp copy:** `Vocoder::Run` puts ~1.5 MB
  on the stack (`std::array<Side, 54> sides_`), which overflows the 1 MB Windows stack
  (`0xC00000FD` in `Vocoder::synthesize`). iOS worker threads have even smaller
  default stacks, so this must be heap-allocated (2-line patch) or OpenV7 must run on
  a thread with a multi-MB stack.

## What was verified locally

Environment: Intel i5-8365U (4 cores / 8 threads), Windows, clang-cl 23.1.5 with
VS 2026 Build Tools, release `/O2`. Build and outputs live only in
`C:\Users\Utente\AppData\Local\Temp\opencode\openv7\`; nothing in the repo's source
tree was changed.

Build notes for a hand-rolled (non-CMake) build:
- MSVC/clang-cl needs `/D_USE_MATH_DEFINES` (`fft.cpp`, `vocoder.cpp` use `M_PI`);
  CMake adds it for `WIN32`.
- clang-cl needs `clang_rt.builtins-x86_64.lib` when linking because
  `networks.cpp`/`vocoder.cpp` call `__builtin_cpu_init`/`__builtin_cpu_supports`.
- `clang-cl` ignores `-ffp-contract=off`; pass `/clang:-ffp-contract=off` (Apple
  clang accepts the normal flag).

`--list` loaded all five banks and printed voice types and speaker rows. A 4-note
Japanese score (`あさひる`, 2400 ticks @ 120 BPM) and a 2-note English score
(`hello world`, with `--native-dir C:\Program Files\VOCALOID7\Editor`) rendered
correctly. At 120 BPM/480 ticks per quarter the output length is
`0.5 s preroll + score seconds + 1.5 s tail`:
- JA 2400 ticks = 2.5 s -> 4.50 s WAV (198,450 frames)
- EN 960 ticks = 1.0 s -> 3.00 s WAV (132,300 frames)

Measurements (4.5 s JA score, default voice type, release build):

| Bank | Voice types | `.vtb2` | Load | Render | Speed | WAV RMS / peak |
|---|---|---|---|---|---|---|
| AI_Megpoid | 8 | 22.5 MB | 0.11 s | 0.94 s | 4.8x | 0.0715 / 0.309 |
| asa | 3 | 22.4 MB | 0.11 s | 1.05 s | 4.3x | 0.0371 / 0.232 |
| KazehikiV | 3 | 22.4 MB | 0.11 s | 1.03 s | 4.4x | 0.0535 / 0.317 |
| LUCI | 6 | 22.4 MB | 0.11 s | 0.94 s | 4.8x | 0.0352 / 0.203 |
| NurseRobot_TypeT | 2 | 22.4 MB | 0.11 s | 1.01 s | 4.4x | 0.0418 / 0.145 |

English (`hello world`, asa): 3.00 s, loaded 0.11 s, rendered 0.57 s (5.3x), RMS
0.0387 / peak 0.192; 16-bit-float-data WAV 529,244 bytes.

Peak working set for one LUCI render: ~70 MB (sampled from `Get-Process`).

Timing caveat: English audio starts around 0.2 s, before the nominal tick-0 position
at 0.5 s (consonant/onset spill into the preroll). Do not blindly cut the first 0.5 s;
aligning output start to `project_time - 0.5 s` preserves the onset.

Per bank facts from the manifests:
- All five use `Format="vocaloid/7/voice-bank-manifest.v1"`, `Version="7.0.0"`,
  `TModelName="../../Model/VOCALOID7"`.
- From `...\Common Files\VOCALOID7\VoiceBank\<bank>` that resolves to
  `...\Common Files\VOCALOID7\Model\VOCALOID7.vtmg` (148,942 bytes, present).
  `VOCALOID6.vtmg` is the same size but not referenced.
- `G2PAManager_ENG.dll` (9.66 MB) is at `C:\Program Files\VOCALOID7\Editor\`.
- `ParamAtk` appears in AI_Megpoid and NurseRobot_TypeT manifests; OpenV7's parser
  ignores it (documented as unsupported). `[[Timing]]`, `S5Attack` etc. are also
  unsupported by OpenV7.
- `.vmanifest` files have a binary tail after `[[/VoiceBank]]` (likely a signature);
  OpenV7 stops parsing at that line. Catalog detection should only look for the
  extension / first lines, not require valid UTF-8 for the whole file.

## OpenV7 API and data format

The zip contains `include/openv7/`, `src/` (24 `.cpp`, ~253 KB), `tools/openv7_render.cpp`,
`tests/`, `examples/`, `CMakeLists.txt`, `README.md`. **No LICENSE file** is in the zip;
confirm licensing before vendoring. The zip also has no `capi.cpp` (the fork's main
branch did have one when checked), so the zip and fork main should be compared before
pinning a version.

C++ API (`voice.hpp`):
- `Voice voice(directory, VoiceOptions{voice_type, speaker, native_language})`;
  constructor loads manifest, timbre (`.vtb2`), pitch (`.vpit`), timing (`.vtmg`),
  phoneme frontend and vocoder weights.
- `RenderResult voice.render(const Score&) const` -> `samples` (float mono,
  44.1 kHz) and `pitch` (5 ms pitch track); audio is 44.1 kHz float mono, tick 0 at
  0.5 s, output includes the tail.
- `voice.phoneme_positions(score)` for phoneme timing; `voice.speakers()`.
- Errors are C++ exceptions (`InvalidDataError`, `std::out_of_range`, ...); an
  `extern "C"` wrapper must catch everything and return error strings.
- `Score` fields: `tempoBpm` (single constant tempo), `languageId` (0 JA, 1 EN,
  4 ZH), `take` 0-4, monophonic non-overlapping notes (`startTick`, `durationTick`,
  `pitch` MIDI, `lyric` or `phonemes`, `phoneticHint`, `languageId`, `phonemeTicks`,
  `aiParams`, `vibrato`), optional `pitch` + `pitchTicks` (absolute MIDI cents,
  A4 = 6900), `controllers` (`Expression`, `Dynamics`, `S5Air`, `S5Character`),
  `breaths`.
- Ticks are 480 per quarter note. Notes are validated (monophonic, no overlaps).
- `tools/openv7_render.cpp` is a ready-made reference for the JSON score -> WAV flow.
- `parallel.cpp` has a process-global thread pool sized `hardware_concurrency()`
  (workers are created on first parallel call and joined in a static destructor);
  `render()` also uses one `std::async` per call.

## iOS portability findings

Good:
- Engine sources contain no Windows headers, no `LoadLibrary`, no dynamic loading.
- x86 fast paths are guarded with `#if defined(__x86_64__) || defined(__i386__)`
  (`networks.cpp`, `vocoder.cpp`); arm64 gets the generic scalar fallback, so it
  compiles without AVX2 and stays correct.
- `g2p.cpp` does **not** load `G2PAManager_ENG.dll` as code. It reads the file as raw
  bytes, parses its PE sections and extracts the English dictionary strings. It works
  on iOS as long as the user supplies the DLL in a `--native-dir`-style folder.
  Japanese and Chinese G2P need no external file.
- Only standard C++20 (`std::filesystem`, `std::thread`, `std::span`, `std::bit_cast`,
  `std::from_chars`) is used.

Issues to fix/handle:
1. **Stack overflow (blocker):** `Vocoder::Run::sides_` is
   `std::array<Side, Vocoder::Lookahead + Chunk>` = 54 x 7,182 floats = 1,551,312
   bytes (~1.48 MiB) on the stack. With a 1 MB Windows stack this crashes with
   `0xC00000FD` inside `Vocoder::synthesize` (`vocoder.cpp:569`); `--no-audio` works.
   iOS secondary threads default to far less than that, and RynthVX renders on worker
   threads, so it would crash on device too. Local fix (heap):
   ```c++
   // in Run's constructor
   sides_.resize(Vocoder::Lookahead + Chunk);
   // member
   std::vector<Side> sides_;
   ```
   Alternative: run the render on a thread explicitly created with an 8 MB stack.
   Heap allocation is preferred.
2. **C++ runtime at app link:** the Xcode project (`ios/project.yml`) has no
   `-lc++` in `OTHER_LDFLAGS`. A static OpenV7 archive needs `-lc++` (and C++20
   standard library) at final link. Add it to `OTHER_LDFLAGS`.
3. **CI compilers:** `.github/workflows/ios.yml` creates `cc-ios-device` /
   `cc-ios-sim-*` wrappers and sets `CC`; there is no `CXX` wrapper yet. Add
   `clang++ -arch ... -isysroot "$SDK" -miphoneos-version-min=15.0` wrappers and
   pass `CXX` to cargo, or compile with `$CC` (clang can compile C++ if given
   `-std=c++20` and `-x c++`; Apple needs `-stdlib=libc++`).
4. **`std::thread` pool on iOS:** 9 logical cores on M4 means ~8 workers are created
   on first render; those mix performance and efficiency cores. No cancellation
   exists inside OpenV7; a stop button cannot abort an in-flight render until it
   returns. Consider one cached `Voice` per (bank, voice type, speaker) and serialize
   renders. Pool static destructor joins at process exit; verify app termination
   remains clean.
5. **`std::filesystem` and model resolution:** OpenV7 resolves `TModelName` relative
   to the bank directory (`<bank>/../../Model/VOCALOID7.vtmg`). On iOS, if the user
   links only `VOCALOID7/VoiceBank/<bank>` as a security-scoped folder, the `../../Model`
   path escapes the granted root and fails. Users should link/copy the `VOCALOID7`
   root (`VoiceBank/` + `Model/`) or RynthVX must stage/symlink or patch an override
   model directory. Copying just the bank folder is not enough.
6. **Vendoring/licensing:** no LICENSE in the OpenV7 zip; the fork is the user's own
   repository, confirm the intended license/attribution before committing sources.

## RynthVX integration sketch

1. **Vendor & build**
   - Add `native/openv7/` with `include/openv7` and `src/*.cpp` from the pinned zip,
     with the stack patch applied; optionally keep a `PATCHES.md` describing it.
   - Add `native/openv7/build.rs`: compile each `.cpp` with C++20, optimization,
     `-ffp-contract=off`, `-fPIC` (Apple), `-D_USE_MATH_DEFINES` (MSVC); archive
     with `ar crs` on Apple (same pattern as `native/build.rs` for R1); static link
     into the app. On Windows static linking needs matching CRT with Rust or a
     DLL like R1; test.
   - Add a tiny `extern "C"` wrapper (e.g. `ov7_list`, `ov7_render`, `ov7_free`) that
     owns all C++ exceptions and copies samples out; mirror the fork's `capi.cpp`
     shape if convenient.
   - Update `ios.yml` (CXX wrappers) and `ios/project.yml` (`-lc++`).
2. **Rust module** `src/synthesis/vocaloid7/`: FFI bindings, `Voice` handle cache,
   score JSON builder, output conversion.
3. **Catalog/Product Manager**
   - `VoiceCatalog::scan_raw`/`scan_bank`: detect `.vmanifest` in a directory
     (cheap; do not load `.vtb2` during scanning). Add a V7 entry shape (new
     `VoiceFamily::Vocaloid7` or a parallel kind; current `VoiceCatalogEntry` requires
     `VoiceConfiguration`, which V7 banks do not have). Derive a stable `database_id`
     from bank folder/manifest; read `BankName`, `VoiceTypeName`s for display.
   - Cache version bump if the catalog shape changes (`voice_cache::VERSION`).
   - Your 5 banks sit under `VoiceBank/<bank>`, which the current max-depth-4
     container scan would reach if the user points a root at the `VOCALOID7` folder.
4. **Score mapping**
   - Notes -> `startTick`/`durationTick` at 480 ticks/quarter (RynthVX tick grid must
     be rescaled), `pitch` = round(MIDI), `lyric` from the note text.
   - Single `tempoBpm` only: split renders at tempo changes or support constant-tempo
     projects first. Notes must be monophonic; handle overlaps/chords explicitly.
   - Pitch curve -> `pitch` + `pitchTicks` in absolute MIDI cents (A4 = 6900).
   - Optional: map RynthVX dynamics/expression to `Dynamics`/`Expression` events,
     vibrato to `vibrato`, AI params if exposed.
   - Lyrics: easiest is to pass lyric text and use OpenV7's own G2P (JA/EN/ZH); if
     RynthVX pre-phonemizes, pass `phonemes` instead (V7 phoneme alphabet is different
     from R1/R2/SV and needs a mapping table).
5. **Audio placement**
   - Output is 44.1 kHz mono float with 0.5 s preroll and 1.5 s tail (length =
     `(0.5 + score + 1.5) s`), onset may start before 0.5 s. Place the buffer at
     project position `-0.5 s` and trim/keep as needed, then resample to the
     project/live rate (`LIVE_SAMPLE_RATE = 48_000`).
   - Reuse any existing mono->stereo/resampling path; check `Vocoder::Latency` and
     `FrameSynth` latency are already compensated in the reference CLI output
     (samples line up with tick 0 + preroll within the 0.2 s onset observation).
6. **Settings**
   - Optional "English G2P file" / native-dir setting pointing at a user-supplied
     `G2PAManager_ENG.dll`; never bundle or commit it or any voicebank.
   - Ensure external-disk bookmarks grant access to the `VOCALOID7` root so
     `../../Model/VOCALOID7.vtmg` resolves.

## Voice type selection (integrated adapter)

- RynthVX exposes a V7 bank's manifest voice types as vocal modes; a project's choice is stored
  in `voice.vocalModeParams` using the bank's own mode names.
- SVP files imported from VOCALOID6/7 carry the previous singer's mode set in the same field
  (e.g. `{Ballade:150, Belt:50, Low:45, Power:65, Solid:35}`). Those names are foreign to most
  V7 banks; a coincidental name match (`Power` in KazehikiV) is not a selection, and reading it
  made the adapter render KazehikiV `Power` instead of the bank default `Normal`.
- Rule in `pick_voice_type`: trust `vocalModeParams` only when every named mode belongs to the
  bank (strongest value above zero wins); otherwise fall back to the legacy
  `v7:<Bank>:<VoiceType>` suffix, then the bank's first manifest voice type.
- Probe check: with the rule, `v7:KazehikiV` renders `Normal` (spectral match against the
  standalone OpenV7 render: correlation 0.94-0.97, versus 0.89-0.93 for `Power`), and the older
  `v7:AI_Megpoid:Native` project still renders `Native` through the legacy suffix.
- OpenV7 pitch observations: the 1-2.5 semitone f0 dips at the end of short notes come from the
  next note's consonant dip/onset in the bank's `.vpit` pitch model (smoothing bleeds them into
  the preceding vowel), not from the adapter. The adapter does not yet forward SVP per-voice
  controllers (`S5Air`, `S5Character`, `Expression`, `Dynamics`), note `aiParams`, vibrato or
  take selection.

## Risks / open items

- **Audio quality** was only checked here for non-silence, length and plausible RMS.
  The OpenV7 README says the engine stages match the editor's `S5API.dll`, but the
  surrounding steps (vibrato post-processing, air mix, dynamics/gate curves, section
  splitting, resampling) are "faithful in structure, unconfirmed in detail".
- **Speed on arm64** is unmeasured. Local x86 used AVX2/FMA fast paths (4.3-4.8x
  real time on a 4-core 2019 laptop); the iPad will run the scalar fallback. M4 P-cores
  are much faster per core, so real time is likely but must be benchmarked. If slow,
  add NEON/Accelerate to the `gemm`/vocoder hot loops or cache rendered sections.
- **Memory**: ~70 MB process working set on Windows for one bank; iPad with 8 GB
  should be fine, but loading 5 banks' `Voice` objects simultaneously would add up.
  Start with one loaded voice at a time or a small LRU.
- **Upstream drift**: fork main vs zip differ (`capi.cpp`); pick a commit (or copy the
  zip contents into the repo under `native/openv7/`) and document it.
- **License**: OpenV7 zip has no license file; confirm before redistribution.
- `ParamAtk` / `[[Timing]]` / `S5Attack` unsupported by OpenV7; `ParamAtk` is present
  in two of your five banks, so those banks will ignore its attack offset.
- **English** requires the user's `G2PAManager_ENG.dll`; JA/ZH work without it.
- **Legacy banks**: V3/V4/V5 and VOCALOID6 are out of scope for this engine.

## Suggested next steps (small, testable)

1. Patch the stack bug in the vendored copy, add the C wrapper + `build.rs`, and get
   `aarch64-apple-ios` CI to compile and link (no UI yet).
2. On Windows, use the same wrapper from Rust to render one real bank in a test
   (`cargo test`/CLI) and compare with the standalone CLI output.
3. Add `.vmanifest` catalog entries so V7 banks show up in the Product Manager
   (read-only, no rendering), with cache-version bump.
4. Wire one render path (Japanese lyrics, constant tempo, no pitch curve) into a
   single note segment; play it in the app.
5. Test on iPad: install, link the `VOCALOID7` root from Files/external disk, measure
   load/render time on device, then add English native-dir and pitch/controller
   mapping.

## Local artifacts (temp only, not committed)

- `C:\Users\Utente\AppData\Local\Temp\opencode\openv7\OpenV7\` — extracted zip, with
  the `vocoder.cpp` `sides_` change.
- `C:\Users\Utente\AppData\Local\Temp\opencode\openv7\build\openv7_render.exe` —
  local clang-cl release CLI.
- `C:\Users\Utente\AppData\Local\Temp\opencode\openv7\out-{ja,en,<bank>}.wav` —
  test renders.
