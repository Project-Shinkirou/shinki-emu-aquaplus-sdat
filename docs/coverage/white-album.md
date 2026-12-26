# shinki-emu-aquaplus-sdat — Windows sample audit

Manager family: `aquaplus-sdat`. Plugin: `shinki.emu.aquaplus-sdat`.

## Samples

| ID | Edition | Original build | VM | Checks |
|---|---|---|---|---|
| WA1-CHN | WHITE ALBUM Memories like Falling Snow, Steam PC, CHN | Original backup SHA-256 `9b921c91c782615b4104eed4326bd3ee3ddc59449266bab8a27406a959285ba3`; local installation has a separate executable; patch status unknown | Script::CWAScript binary, CPack | Windows x86-64 host, x86 reference; product revision unknown |

Public references: [Steam script patch, ENG path](https://github.com/JuicyStandoffishMan/WhiteAlbumRestorationPatch), [MotionPortrait production tools](https://www.4gamer.net/games/107/G010790/20100624013). These do not establish binary compatibility with other editions.

## Instructions and branches

`454E10` mounts the localized pack; `455570` adds `.bin` when `Script.flag` is present. `453630` reads a token and u8 argument count, then typed operands. Tags 8 and 15 include a u32 ID, u16 line, u8 field and terminated text. Loader `4501D0` preprocesses the stream, including Start and Run → 69. The final switch is at `44B989` (table `44D470`), not the loader. Counts are static, not execution coverage. Each row names one observed operand count or an unobserved dispatch entry. All unverified semantics remain open.

| Branch | Token | Arguments | Occurrences | Original target | Status |
|---|---|---:|---:|---|---|
| WA-00-0 | `integer` | 0 | 2 | `0044CB73` | Decoded; parity pending |
| WA-07-0 | `symbol` | 0 | 1 | `0044CB73` | Decoded; parity pending |
| WA-08-- | `text` | - | 0 | `0044B990` | Not observed |
| WA-09-- | `reserved` | - | 0 | `0044CB73` | Not observed |
| WA-0A-- | `reserved` | - | 0 | `0044CB73` | Not observed |
| WA-0B-- | `reserved` | - | 0 | `0044CB73` | Not observed |
| WA-0C-- | `#include` | - | 0 | `0044CB73` | Not observed |
| WA-0D-- | `#define` | - | 0 | `0044CB73` | Not observed |
| WA-0E-- | `#variable` | - | 0 | `0044CB73` | Not observed |
| WA-0F-0 | `text` | 0 | 47118 | `0044B990` | Decoded; parity pending |
| WA-10-- | `reserved` | - | 0 | `0044CB73` | Not observed |
| WA-11-1 | `Start` | 1 | 1090 | `0044CB73` | Decoded; parity pending |
| WA-12-0 | `End` | 0 | 1105 | `0044B99F` | Decoded; parity pending |
| WA-13-1 | `Wait` | 1 | 3080 | `0044B9AE` | Decoded; parity pending |
| WA-13-2 | `Wait` | 2 | 110 | `0044B9AE` | Decoded; parity pending |
| WA-14-0 | `Run` | 0 | 2083 | `0044CB73` | Decoded; parity pending |
| WA-15-4 | `Q` | 4 | 133 | `0044BA3A` | Decoded; parity pending |
| WA-16-3 | `B` | 3 | 1520 | `0044BA76` | Decoded; parity pending |
| WA-16-4 | `B` | 4 | 1150 | `0044BA76` | Decoded; parity pending |
| WA-16-5 | `B` | 5 | 1 | `0044BA76` | Decoded; parity pending |
| WA-16-6 | `B` | 6 | 1 | `0044BA76` | Decoded; parity pending |
| WA-16-10 | `B` | 10 | 73 | `0044BA76` | Decoded; parity pending |
| WA-17-3 | `BC` | 3 | 64 | `0044BA85` | Decoded; parity pending |
| WA-17-4 | `BC` | 4 | 65 | `0044BA85` | Decoded; parity pending |
| WA-18-3 | `V` | 3 | 96 | `0044BA94` | Decoded; parity pending |
| WA-18-4 | `V` | 4 | 165 | `0044BA94` | Decoded; parity pending |
| WA-18-8 | `V` | 8 | 3 | `0044BA94` | Decoded; parity pending |
| WA-18-9 | `V` | 9 | 4 | `0044BA94` | Decoded; parity pending |
| WA-18-10 | `V` | 10 | 41 | `0044BA94` | Decoded; parity pending |
| WA-18-11 | `V` | 11 | 9 | `0044BA94` | Decoded; parity pending |
| WA-19-- | `H` | - | 0 | `0044CB73` | Not observed |
| WA-1A-3 | `S` | 3 | 61 | `0044BAA3` | Decoded; parity pending |
| WA-1B-0 | `SS` | 0 | 1 | `0044BBCD` | Decoded; parity pending |
| WA-1C-3 | `Z` | 3 | 36 | `0044BC1F` | Decoded; parity pending |
| WA-1D-2 | `BRotation` | 2 | 1 | `0044BD61` | Decoded; parity pending |
| WA-1E-2 | `CutIn` | 2 | 6 | `0044BE04` | Decoded; parity pending |
| WA-1E-3 | `CutIn` | 3 | 9 | `0044BE04` | Decoded; parity pending |
| WA-1E-4 | `CutIn` | 4 | 3 | `0044BE04` | Decoded; parity pending |
| WA-1F-0 | `CutOut` | 0 | 2 | `0044BEBC` | Decoded; parity pending |
| WA-1F-1 | `CutOut` | 1 | 10 | `0044BEBC` | Decoded; parity pending |
| WA-1F-2 | `CutOut` | 2 | 3 | `0044BEBC` | Decoded; parity pending |
| WA-20-5 | `C` | 5 | 8756 | `0044BF75` | Decoded; parity pending |
| WA-20-6 | `C` | 6 | 15 | `0044BF75` | Decoded; parity pending |
| WA-20-8 | `C` | 8 | 33 | `0044BF75` | Decoded; parity pending |
| WA-21-1 | `CR` | 1 | 1314 | `0044BF84` | Decoded; parity pending |
| WA-21-2 | `CR` | 2 | 84 | `0044BF84` | Decoded; parity pending |
| WA-21-3 | `CR` | 3 | 40 | `0044BF84` | Decoded; parity pending |
| WA-22-0 | `WN` | 0 | 12530 | `0044BF93` | Decoded; parity pending |
| WA-22-1 | `WN` | 1 | 23967 | `0044BF93` | Decoded; parity pending |
| WA-23-0 | `WR` | 0 | 3854 | `0044BFF4` | Decoded; parity pending |
| WA-24-1 | `M` | 1 | 800 | `0044C09B` | Decoded; parity pending |
| WA-24-2 | `M` | 2 | 1 | `0044C09B` | Decoded; parity pending |
| WA-24-3 | `M` | 3 | 9 | `0044C09B` | Decoded; parity pending |
| WA-24-4 | `M` | 4 | 3 | `0044C09B` | Decoded; parity pending |
| WA-25-0 | `MS` | 0 | 4 | `0044C0AA` | Decoded; parity pending |
| WA-25-1 | `MS` | 1 | 850 | `0044C0AA` | Decoded; parity pending |
| WA-26-1 | `MV` | 1 | 2 | `0044C0DE` | Decoded; parity pending |
| WA-26-2 | `MV` | 2 | 5 | `0044C0DE` | Decoded; parity pending |
| WA-27-- | `SE` | - | 0 | `0044C12D` | Not observed |
| WA-28-5 | `SEP` | 5 | 1060 | `0044C218` | Decoded; parity pending |
| WA-29-1 | `SES` | 1 | 29 | `0044C300` | Decoded; parity pending |
| WA-29-2 | `SES` | 2 | 172 | `0044C300` | Decoded; parity pending |
| WA-2A-2 | `SEV` | 2 | 4 | `0044C353` | Decoded; parity pending |
| WA-2A-3 | `SEV` | 3 | 5 | `0044C353` | Decoded; parity pending |
| WA-2B-1 | `VV` | 1 | 13410 | `0044C45D` | Decoded; parity pending |
| WA-2B-2 | `VV` | 2 | 359 | `0044C45D` | Decoded; parity pending |
| WA-2C-4 | `SetRain` | 4 | 3 | `0044C4A8` | Decoded; parity pending |
| WA-2D-1 | `ResetRain` | 1 | 3 | `0044C5B1` | Decoded; parity pending |
| WA-2E-2 | `SetDate` | 2 | 1 | `0044C64C` | Decoded; parity pending |
| WA-2F-2 | `AddDate` | 2 | 56 | `0044C6BB` | Decoded; parity pending |
| WA-30-1 | `SetTimeMode` | 1 | 1753 | `0044C711` | Decoded; parity pending |
| WA-30-2 | `SetTimeMode` | 2 | 51 | `0044C711` | Decoded; parity pending |
| WA-31-1 | `SetShowDate` | 1 | 8 | `0044C75C` | Decoded; parity pending |
| WA-32-0 | `PauseAnime` | 0 | 10 | `0044C77E` | Decoded; parity pending |
| WA-33-0 | `ResumeAnime` | 0 | 10 | `0044C791` | Decoded; parity pending |
| WA-34-0 | `SetSunshine` | 0 | 22 | `0044C7A4` | Decoded; parity pending |
| WA-35-0 | `ResetSunshine` | 0 | 26 | `0044C7F3` | Decoded; parity pending |
| WA-35-1 | `ResetSunshine` | 1 | 2 | `0044C7F3` | Decoded; parity pending |
| WA-36-3 | `SetSnow` | 3 | 43 | `0044C86E` | Decoded; parity pending |
| WA-36-4 | `SetSnow` | 4 | 2 | `0044C86E` | Decoded; parity pending |
| WA-36-5 | `SetSnow` | 5 | 7 | `0044C86E` | Decoded; parity pending |
| WA-37-0 | `ResetSnow` | 0 | 12 | `0044C87D` | Decoded; parity pending |
| WA-37-1 | `ResetSnow` | 1 | 40 | `0044C87D` | Decoded; parity pending |
| WA-37-2 | `ResetSnow` | 2 | 3 | `0044C87D` | Decoded; parity pending |
| WA-38-0 | `SetSigh` | 0 | 27 | `0044C941` | Decoded; parity pending |
| WA-39-0 | `ResetSigh` | 0 | 31 | `0044C9A2` | Decoded; parity pending |
| WA-3A-1 | `PlayMovie` | 1 | 12 | `0044CA03` | Decoded; parity pending |
| WA-3B-- | `StopMovie` | - | 0 | `0044CB73` | Not observed |
| WA-3C-0 | `SV` | 0 | 17 | `0044CA12` | Decoded; parity pending |
| WA-3C-2 | `SV` | 2 | 48 | `0044CA12` | Decoded; parity pending |
| WA-3D-1 | `PlaySubScript` | 1 | 57 | `0044CA76` | Decoded; parity pending |
| WA-3E-0 | `StopSubScript` | 0 | 57 | `0044CAEF` | Decoded; parity pending |
| WA-3F-1 | `LoopStart` | 1 | 12 | `0044CB18` | Decoded; parity pending |
| WA-40-0 | `LoopEnd` | 0 | 12 | `0044CB3A` | Decoded; parity pending |
| WA-41-0 | `$` | 0 | 41550 | `0044CC1B` | Decoded; parity pending |
| WA-42-1 | `{` | 1 | 381 | `0044CC7D` | Decoded; parity pending |
| WA-43-0 | `%` | 0 | 185 | `0044CCD6` | Decoded; parity pending |
| WA-44-2 | `SetImpression` | 2 | 3 | `0044CCE5` | Decoded; parity pending |

## Native subsystems

| ID | Source | Evidence | Remaining checks |
|---|---|---|---|
| WA-PACK | `4867A0` | Filename offsets are relative to chunk payload, Pack offsets absolute. 1,106 scripts, one 8,192-byte flag map, 169,796 records | Other localizations and source scripts |
| WA-EVENT | `59AE40`, `5CE0B0`, `44DB60`, `4585C0`, `45A750` | Matched all 887 events and 416 panels against native record widths and scalar fields; five enabled event names S99016–S99020 absent from CHN pack | Selection priority, calendar, scheduling, endings and unlocks |
| WA-UI | `46E970`, `4709E0`, `470DA0`, `461B80` | Title, options, frame-based transitions | Native save/load, map, galleries, settings and backlog parity |
| WA-MEDIA | `495090`, `4B5780`, `436480`, `403370` | 16 loose textures decoded, MOTI v19, BMAM v3 | Pose, expressions, lip sync, camera, weather and fades; movie and audio synchronization |
| WA-AUDIO | `430660`, `44D640` | Voice names use event, line × 10 + field and voice mask | Audible output and device compatibility not established by null audio |

## Regressions

| ID | Inputs | Expected outcome | Evidence |
|---|---|---|---|
| WA-INDEX | `cargo run --example audit -- <Script.sdat>` | Exact end of every record and archive name lookup | 1,106 scripts, 52 tags, 169,796 records |
| WA-TEX | `cargo run --release --example textures -- <Data> <locale>` | Width × height × 4 bytes | 16 textures |
| WA-RUN | `examples/prologue.json`, clocked `nullaudiodevice` | Notice → title → menu → new game → dialogue | Manager Windows, captured 1920×1080 frames |
| WA-SAVE | Second page, first slot, then restart in the same disposable data directory | Original dialogue restored | Equal pixel hashes for pre-save, load, quick load, and a separate process loading the slot |
| WA-CHOICE | Save at the first two-way choice, select each answer in an isolated copy | Branch-specific events, then convergence | S00035 vs S00036, both continue through S00037 to S00050 |
| WA-CLOCK | Rapid advance while loading large textures and fonts | No growing PCM debt or rejected input | Manager processed 188 inputs in 1,080 samples after switching to the host's accepted/played counters |
| WA-INTRO | Logo sequence, title, prologue movie | Render both media types | MPEG-4 Visual/AAC 5.0 and AVC/AAC stereo captured; no physical sound device used |
| WA-DAY | Continue after the opening, then choose a location and a topic | Calendar and scheduled scene changes | Captured two actors, date card, map, topic selection and subsequent events |
| WA-TALK | Select an encounter, wait for its introduction, choose a topic | The table supplies the preamble and the selected conversation | P29020 → P29030 → topic selection → P20110; subsequent day entered |
| WA-END | Continue a disposable playthrough into February | Event completion updates global progress independently of manual slots | S10060, WA_ed, return to title and earned gallery access; other endings unverified |
| WA-EXTRA | Reopen the earned system data | Show unlocked and locked content separately | Captured album, locked thumbnail, unlocked ending preview and music list. All-clear voice page not reached |
| WA-CONFIG | Host font override, fallback, speed and volume settings | Apply settings without changing the game files | Windows Manager, 960×540 at a 30 FPS limit |
| WA-WEB | Chrome, isolated pthread worker, read-only Steam files, clocked null PCM | Title, new game, save, load, pause, resume, close | Rendered dialogue and an isolated quick save; PCM consumption stopped while paused |

## Manager integration

Use a Manager build containing [the aquaplus-sdat family](https://github.com/Project-Shinkirou/ShinkiEMU/commit/6a3c5493a9758b348fac4f7d15ba8bbeee6a2c5f). Point it at the installation directory containing both `Data` and the matching Steam executable. No game content ships with the core.

The session menu provides quick save/load, save/load slots, auto, skip, backlog and settings during story playback. Native settings accept absolute paths to an optional primary and fallback font. Speed and volume values of `-1` retain the in-game settings. Translation affects displayed dialogue, speakers and choices, not saved source text or script offsets.

Native hosts can filter opaque backgrounds and CGs through the GPU scene service. Characters and text are still composed on the CPU. Web uses CPU frames in an isolated worker and stores saves under `aquaplus-sdat/`. Windows uses CoreKit for AVC by default; other platforms use a portable decoder. iOS and OpenHarmony assets are assembly inputs, not directly installable apps.

For Luau `ctx.transform`, `script.extract` takes `Script.sdat` and `{}` or a `script` filename filter. `script.replace` takes an `edits` array: copy each extracted `script`, `offset`, `kind` and exact `text`, then add `replacement`. Preserve script control sequences. Apply to a separate game copy; changing instruction lengths can invalidate existing save offsets.

## Checkpoint

`WA1-CHN`, original Win32 reference, x86-64 Manager. Baseline `e7e5354` was the first package, before font padding, audio clock and UV corrections. The engine reads the matching Steam program's native data sections without executing it. The day table (`5CC398`) contains 686 encounter records for days 4–119. The nine topic tables resolve 305 panel references. The prologue tests use the original `Script.sdat` and isolated saves, never a modified script or pre-unlocked system file.

The release-specific policy lives in `white_album/`. Other releases need independent evidence for their table layouts. Remaining acceptance work: compare every route, unlock, effect, pose and timing branch against the original, including the five references absent from this sample. Device audio, mobile assembly and hardware-specific filters require separate validation.

CoreKit owns host communication, PCM output and packaging. The producer owns the VM clock, input semantics, package decoding and rendering. The White Album module owns edition selection, event/panel rules, title, options and narrative state. No original save or asset belongs in this repository.
