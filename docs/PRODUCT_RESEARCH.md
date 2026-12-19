# Product and interoperability research

December 2026 source review. Release tags and issue reports identify their
own scope. A report shows a workflow failure worth reproducing, while code
shows what an implementation intends for the inspected revision. Neither
establishes Pinch64 behavior. See the [product roadmap](PRODUCT_ROADMAP.md)
for decisions and [N64 ecosystem research](ECOSYSTEM.md) for execution,
hardware, decompilation and source provenance.

See the [Joey64 audit](JOEY64_RESEARCH.md) for source and history behind
D27’s automatic launch, output, progress and optional workflows.

## Migration and content

| Evidence | Design consequence |
| --- | --- |
| Mupen64Plus core release 2.6.0 and current source keep separate cartridge and aggregated four-Pak stores. Its configured names can include a friendly name or short MD5, and EEPROM backing can be larger than the active board. Mupen64Plus-Next exposes a combined `.srm` to RetroArch. ParaLLEl-N64 exposes the common cartridge prefix and a larger variant when a disk is mounted. RetroArch v1.22.2 defaults to per-core save directories. [Mupen64Plus source](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/main/main.c) · [Next layout](https://github.com/libretro/mupen64plus-libretro-nx/blob/8623e490a8773fcb6c10f424cebbdb0ac44e88ea/libretro/libretro_memory.h) · [ParaLLEl-N64 save ABI](https://github.com/libretro/parallel-n64/blob/9c419e3bd0437bdc73430b3fca19a6a8aaf07081/libretro/libretro.c#L4636-L4650) · [RetroArch save default](https://github.com/libretro/RetroArch/blob/v1.22.2/config.def.h#L917-L921) | Save profile selection needs the source/core and its version, actual medium, member offset, board size, byte order and verified content. Support EEPROM's 512-byte and 2 KiB boards, SRAM (including separately scoped larger variants), 128 KiB FlashRAM and 32 KiB Pak images only when verified. Four Pak regions or a disk suffix change the container contract. Preserve unused data where the qualified profile owns it. |
| Project64 uses game-name files with optional unique directories, separate `_Cont_N.mpk` paths and word-swapped SRAM on little-endian hosts. Gopher64 v1.2.4 uses header-derived names plus SHA-256, separate media, guest-order SRAM/FlashRAM and aggregated Paks. RMG uses Mupen64Plus with frontend-specific paths. Gopher64 user reports include filename/sync differences and loss of close-only Transfer Pak changes after a crash. RMG #536 reports rejected state after an update. [Project64 Pak source](https://github.com/project64/project64/blob/1e78614f1621b683e39633068897a8f65b6473d8/Source/Project64-core/N64System/Mips/Mempak.cpp#L17-L65) · [Project64 SRAM source](https://github.com/project64/project64/blob/1e78614f1621b683e39633068897a8f65b6473d8/Source/Project64-core/N64System/SaveType/Sram.cpp#L40-L98) · [Gopher64 save paths](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/ui/storage.rs#L200-L279) · [RMG v0.9.1](https://github.com/Rosalie241/RMG/releases/tag/v0.9.1) · [Gopher64 naming report](https://github.com/gopher64/gopher64/issues/1469) · [Gopher64 Transfer Pak report](https://github.com/gopher64/gopher64/issues/1442) · [RMG snapshot report](https://github.com/Rosalie241/RMG/issues/536) | File extensions, internal display names, filenames and length are hints. Source resolution and validation precede writes. Keep battery-backed data recoverable over hard stops and updates. Support a documented snapshot version/rejection path with recovery independent of external emulator state. |
| simple64 original repository was unavailable during review and its Flathub app repository is archived. Windows descendant simple64X v1.0.0 documents File Open and a ROM list, port reconnect, save/Pak actions and borderless fullscreen. RetroArch database material aggregates sources and uses distinct hashes. No-Intro DAT-o-MATIC catalogs release identities, including regions and revisions. [Archived Flatpak](https://github.com/flathub/io.github.simple64.simple64) · [simple64X v1.0.0](https://github.com/GamesExObscura/simple64X/releases/tag/v1.0.0) · [Libretro Database](https://github.com/libretro/libretro-database) · [DAT-o-MATIC](https://datomatic.no-intro.org/) | Direct Open and an optional library coexist. Match metadata by verified identity, retain unknown and homebrew entries, and preserve source release and provenance. Check rights per dataset, field and artwork source before bundling or caching. Database hashes are lookup keys, while Pinch64's normalized whole-image SHA-256 remains the local identity. |
| The archive and patch mechanisms differ across frontends. RetroArch has content loading/extraction and soft-patching paths. BPS describes source, target and patch CRCs. xdelta implements VCDIFF. [RetroArch content loader](https://github.com/libretro/RetroArch/blob/v1.22.2/tasks/task_content.c) · [BPS specification](https://github.com/Sir-Walrus/Flips/blob/ff216a75df0987047a67d7923567dc4482ce07ac/bps_spec.md#L226-L236) · [VCDIFF RFC 3284](https://www.rfc-editor.org/rfc/rfc3284) · [xdelta upstream](https://github.com/jmacd/xdelta) | Begin with raw content and a BPS pilot bound to an exact base. Some patches expect another source byte order. Verify the declared input view before conversion and normalize the result once resolved. IPS lacks equivalent intrinsic base verification, UPS and VCDIFF have different contracts, and filename conventions alone cannot select a revision. Evaluate a bounded maintained implementation against the actual format and license before adoption. |

A portable library can store user choices, recents and progress references
separately from a disposable metadata index. Index by stable identity with one
or more location references, including archive members and removable devices.
A missing item stays identifiable and can relink without changing its save
association. Scan user-selected folders incrementally, skip inaccessible
locations without blocking Open, and measure cancel latency and memory on a
large or removable collection. A selection from a multi-ROM archive is explicit.
Bound entry count, streamed expansion, working memory and traversal. Measure the
cost of solid 7-Zip archives under the PC beta content-loading target. Nested archives remain deferred. Let users
clear local history. If playtime is added, count actual playing intervals
and define pause/background behavior. Resume uses an explicitly compatible
checkpoint or returns to ordinary saved progress.

A verified patch recipe records the base view and digest, each ordered patch
digest and, when provided, expected intermediate/target values. It resolves to
effective content before hardware selection and save lookup. Report the first
mismatch and preserve all inputs. Conflicts can often be detected by a mismatch
with declared intermediate bytes, while overlapping writes alone do not establish
semantic incompatibility. Use explicit separate progress for modified content
unless a specific, tested interchange is requested. Presentation-only mods
require evidence of unchanged guest effects. Treat cheats, new timings, executable
mods, and game changes as guest-affecting unless their qualified contract says
otherwise. For achievements, keep the service's supported hash and memory-map
contract distinct from Pinch64 identity. A supported frontend decides its own
integrity policy. [Libretro achievements guide](https://docs.libretro.com/guides/retroachievements/) ·
[rcheevos v12.5.0](https://github.com/RetroAchievements/rcheevos/releases/tag/v12.5.0)

Dolphin's cancellable cache and RMG's archive loading supply implementation
comparators. RetroArch #20195 reports drift between direct and playlist
locators. Test both paths through the same resolver. The current libretro N64
DAT includes raw `.z64` and `.v64` records with different hashes for the same
dump. Follow the provider's input representation before recording a lookup
match. Check data rights independently of artwork. The ZIP integration uses
`zip`'s incremental metadata iterator with only Store and Deflate. For the 7-Zip
target, `sevenz-rust2` 0.27.0 (Apache-2.0) offers streaming callbacks and a
single-thread LZMA/LZMA2 path with a Rust decoder. Its encoded-header path builds
an entire decoder chain before exposing archive metadata and passes the same
memory limit to each decoder. The per-decoder check and expanded header size
limit do not bound aggregate memory to the advertised budget. Keep the format
pending a decoder or integration that enforces a total budget before parsing
encoded headers and that qualifies bounded work in solid blocks. GZIP is viable
using the existing Deflate dependency, with single-stream semantics and actual
size, CRC and trailing-data checks still to qualify. It remains secondary to
ZIP and the 7-Zip beta target. [Dolphin file cache](https://github.com/dolphin-emu/dolphin/blob/d15875a37476671217867c7f794ce903d1993493/Source/Core/UICommon/GameFileCache.cpp#L78-L145) ·
[RMG content handling](https://github.com/Rosalie241/RMG/blob/e2bbb66415ef96ffe622b03672eafc11ae7c9e18/Source/RMG-Core/Rom.cpp#L63-L139) ·
[RetroArch #20195](https://github.com/libretro/RetroArch/issues/20195) ·
[Libretro N64 DAT](https://github.com/libretro/libretro-database/blob/493bd57d76085920649f3e2e07fb14c766fc638b/metadat/no-intro/Nintendo%20-%20Nintendo%2064.dat) ·
[7z reader limits](https://github.com/hasenbanck/sevenz-rust2/blob/9aff1a303dc760901bb8691bd3707cf56db1acac/src/reader.rs#L459-L471)

Use Flips and RomPatcher.js as format/usability comparators before selecting a
library. Smash Remix distributes xdelta patches and illustrates a concrete v2
candidate. `rompatch-core` covers several formats, with its own compiled size
ceiling and Git-source availability to evaluate. GLideN64 Rice pack identifiers
and RT64 texture pack conventions differ. Reuse only a supported subset with
measured memory/I/O and verified guest visibility. [RomPatcher.js](https://github.com/marcrobledo/RomPatcher.js/tree/4f17297cd1dc0835a0b0747497fa15f5f63f1623) ·
[Smash Remix distribution](https://github.com/JSsixtyfour/smashremix/blob/5e04fe7fcd023cd43c71f25f89bb6e810d254d55/readme.md#L4-L11) ·
[rompatch-core](https://github.com/GregTheGreek/rompatch-rs/tree/6dbfc09f62d947ce6b5f87929ade9d96040cb75a/crates/rompatch-core) ·
[GLideN64 Rice loader](https://github.com/gonetz/GLideN64/blob/a04081ad6a966a9413bea63a55f502e0dc98bb18/src/GLideNHQ/TxHiResLoader.cpp#L48-L173) ·
[RT64 packs](https://github.com/rt64/rt64/blob/d9817c68ffd7328cd0af383af124971489366e18/TEXTURE-PACKS.md) ·
[RetroAchievements hardcore rules](https://github.com/RetroAchievements/docs/blob/b327e9e241b6e469a433f6fd54805842005eb430/docs/general/hardcore-compliance-requirements.md)

## Achievement-service eligibility

The December 9, 2026 review distinguishes integration capability from service
support. [Libretro memory monitoring](https://docs.libretro.com/guides/memorymonitoring/)
is not by itself RetroAchievements core approval. The current
[hardcore requirements](https://docs.retroachievements.org/general/hardcore-compliance-requirements.html)
include a six-month interval from a new emulator or fork's first public release
before eligibility for approval. Confirm the applicable core/frontend treatment
and current policy before making a Pinch64 support claim. The current
[recomp/decomp policy](https://github.com/RetroAchievements/docs/blob/main/docs/general/recomps-and-decomps.md)
allows existing sets in casual mode with a distinct client identity; native
exports under M6-02 cannot inherit an emulator hardcore claim. Keep these as
future integration constraints. They create no beta dependency or standalone
achievement implementation commitment.

## Presentation and access

| Evidence | Design consequence |
| --- | --- |
| paraLLEl-RDP's VI implementation separates filtering and interlaced field history. ares consumes guest-defined VI state for scanout. [paraLLEl-RDP VI](https://github.com/Themaister/parallel-rdp/blob/1cecd042b2619bc505c12bfdc713808386f2b54d/parallel-rdp/video_interface.cpp#L917) · [ares VI](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/vi/vi.cpp#L81) | Preserve VI parity, timing and native memory effects before output aspect, overscan, integer/noninteger scaling and optional CRT effects. Observe weave/motion tradeoffs and reset history on mode/restore transitions. Avoid stretching as a default. |
| Dolphin separates cache/precompile work from ordinary shader use and its frame dump handles clocks, readbacks and discontinuities. DuckStation separates raw and post-processed screenshot paths. [Dolphin shader cache](https://github.com/dolphin-emu/dolphin/blob/d15875a37476671217867c7f794ce903d1993493/Source/Core/VideoCommon/ShaderCache.cpp#L51) · [Dolphin frame dump](https://github.com/dolphin-emu/dolphin/blob/d15875a37476671217867c7f794ce903d1993493/Source/Core/VideoCommon/FrameDumpFFMpeg.cpp#L526) · [DuckStation screenshot modes](https://github.com/stenzek/duckstation/blob/9b7724568c95569128f59ff16a95f2b49c0a1777/src/core/video_presenter.h#L54) | Attribute pipeline compilation, I/O, GPU waits and pacing separately. Test first usable output and tail latency with a disposable pipeline cache. State which stage a capture represents. Prefer standard window/display capture and representative interoperability with [OBS](https://obsproject.com/kb/display-capture-sources). Internal recording needs a distinct user benefit and clock/encoding/resource evidence. |
| Gopher64 reports document a historic CRT/upscale interaction and a handheld scene with degraded pacing at 2×. RMG reports fullscreen stutter and stuck fullscreen. Vulkan present modes describe queue behavior and do not establish VRR behavior on a monitor. [Gopher64 #385](https://github.com/gopher64/gopher64/issues/385) · [Gopher64 #1468](https://github.com/gopher64/gopher64/issues/1468) · [RMG #519](https://github.com/Rosalie241/RMG/issues/519) · [RMG #531](https://github.com/Rosalie241/RMG/issues/531) · [Vulkan present modes](https://docs.vulkan.org/refpages/latest/refpages/source/VkPresentModeKHR.html) | Test combinations, a quick return to baseline, focus and display switching. Test actual cadence and missed presentation deadlines for declared 50/60 Hz, high-refresh or VRR modes using the actual display/compositor. HDR and frame interpolation add color/timing/history costs and remain evidence-led. |
| mGBA audio-device removal report illustrates lost output as a lifecycle issue. SDL 3.4.22 supports logical audio-device migration. RMG and PCSX2 reports show port takeover and indistinguishable devices in practice. [mGBA #3889](https://github.com/mgba-emu/mgba/issues/3889) · [SDL audio default semantics](https://github.com/libsdl-org/SDL/blob/release-3.4.22/include/SDL3/SDL_audio.h#L63) · [RMG #329](https://github.com/Rosalie241/RMG/issues/329) · [PCSX2 #11816](https://github.com/PCSX2/pcsx2/issues/11816) | Recover the host stream without resetting the guest. Make disconnect and ambiguous reassignment visible, preserve unaffected slots, and distinguish host commands from guest buttons. Verify focus-loss releases and default-device switches. |
| Gopher64 documents UI translations. AccessKit describes platform accessibility integration and assistive technology limits, and Android supplies pseudolocales. Pinch64's diagnostic Android `MainActivity` declares non-focusable buttons and inline English strings. [Gopher64 translations](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/data/translations/README.md) · [AccessKit developer guidance](https://github.com/AccessKit/accesskit/blob/f0a9cb92e8fe231290b17254b396390d258f1082/README-APPLICATION-DEVELOPERS.md#L15) · [Android pseudolocales](https://developer.android.com/guide/topics/resources/pseudolocales) · [Pinch64 diagnostic](../android/app/src/main/kotlin/io/github/boburning/pinch64/MainActivity.kt) | Qualify a real keyboard, controller and screen-reader journey on relevant hosts, including modal recovery and scalable labels. Treat stable strings/plurals, Unicode and RTL as UI design inputs. Compare toolkit alternatives only after exercising a concrete user-facing gap. Native widgets and an accessibility tree alone do not prove usability. |

Preserve a single native starting configuration and progressively disclose
authorized controls. Qualify scope before offering an authenticity preset,
deinterlacing mode, texture replacement, or output interpolation. A wider
viewport cannot recover scene data the guest culled. A frame-rate patch can change
game rules and scheduler behavior. A host filter can remain presentation-only
when native feedback and required scanout are unchanged. Under libretro, keep
pacing, geometry, shader and capture decisions with the frontend where it owns
them. [Libretro API](https://github.com/libretro/RetroArch/blob/v1.22.2/libretro-common/include/libretro.h)

### Audio and progress: use existing host facilities deliberately

The December 11 comparison found a useful reuse question, not a demonstrated
audio defect. Pinch64's shared resampler handles rational guest sample timing
and serves both standalone and libretro. SDL3 already provides audio-stream
resampling, dynamic frequency ratios and input-format changes that preserve
previously queued input. Before extending custom standalone conversion or drift
control, M4-04 should compare those existing facilities against the actual
latency, transition, quality and queue-cost need. Preserve the shared portable
path and frontend ownership where they are required. SDL's queued-byte count is
in the input representation; dividing by output-frame size is invalid when the
formats differ or queued formats change. No library migration is approved by
this source review.
[Current shared audio](https://github.com/boburning/pinch64/blob/b6c67cc6b41843f4d044da15b73871e90dcb1406/crates/pinch64-host/src/audio.rs) ·
[Inspected SDL 3.4.22 contract](https://github.com/libsdl-org/SDL/blob/4efb4a0d95e8187a77f2574d197e6843e483c5bf/include/SDL3/SDL_audio.h) ·
[SDL format transitions](https://wiki.libsdl.org/SDL3/SDL_SetAudioStreamFormat) ·
[Frequency ratio](https://wiki.libsdl.org/SDL3/SDL_SetAudioStreamFrequencyRatio) ·
[Queue units](https://wiki.libsdl.org/SDL3/SDL_GetAudioStreamQueued)

Dolphin's 2506 explanation and mixer source separate underrun concealment from
emulated progress: overlapping audio granules can cover a small gap, while long
slowdowns produce artifacts. Such a host technique cannot establish full-speed
guest execution or repair missing guest samples. Qualify any future concealment
with raw PCM, actual underruns, latency and paced delivery separately.
[Developer rationale](https://dolphin-emu.org/blog/2025/06/04/dolphin-progress-report-release-2506/) ·
[Pinned mixer](https://github.com/dolphin-emu/dolphin/blob/18e22a31290c16bbe7d313c43f0eb8f9bed6ec9d/Source/Core/AudioCommon/Mixer.cpp)

DuckStation's inspected save path distinguishes worker completion from a request
and keeps an undo state for failed loads. These reinforce progress/error
semantics, not compatibility with its state format. Pinch64 already repaired
failed renderer restore and exclusive save/diagnostic staging in #573/#577;
retain those stronger local guarantees, including its documented durability
boundary. A successful atomic rename in another application does not by itself
establish durable directory metadata or permission to clear pending progress.
[Save/load source](https://github.com/stenzek/duckstation/blob/ada62605141b8847e8d85d90ff978ba9c5228a1d/src/core/system.cpp) ·
[Restore repair](https://github.com/boburning/pinch64/pull/573) ·
[Destination/staging repair](https://github.com/boburning/pinch64/pull/577)

## Distribution and launcher contracts

The [M5-05 package plan](IMPLEMENTATION_PLAN.md#package-and-updater-qualification)
owns the December 18 delivery sequence under the [zero-spending constraint](../CONTRIBUTING.md#files-privacy-costs-and-license).
AppImage is the preferred Linux direction; every route still needs qualification.
Other format and engine options below are research, not parallel delivery projects.

| Route | Sequence and evidence |
| --- | --- |
| Windows | Prove the portable bundle's update path before evaluating an installer from the same engine. WinGet can follow with a maintenance owner. Platform signing, SmartScreen reputation and update authentication are distinct; a free certificate program is conditional. [RMG distribution](https://github.com/Rosalie241/RMG/releases/tag/v0.9.1) · [WinGet publishing](https://learn.microsoft.com/en-us/windows/package-manager/package/) · [Microsoft reputation guidance](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation) · [SignPath conditions](https://signpath.org/terms) |
| Linux and handheld | Prefer AppImage as the single direct route for Stable and Preview, retaining the existing tarball until qualification. Embedded update information and a bundled updater can support in-app updating; executable permission and actual host compatibility still need attention. Flathub is a later option with portal/device/runtime checks and an update owner. Its current new-app rules require Stable acceptance first and exclude nightly snapshots; another emulator's repository is not proof of eligibility. Deck/EmuDeck support remains separately qualified. [AppImage updates](https://docs.appimage.org/packaging-guide/optional/updates.html) · [Running AppImages](https://docs.appimage.org/user-guide/run-appimages.html) · [Flathub requirements](https://docs.flathub.org/docs/for-app-authors/requirements) · [RMG storage report](https://github.com/Rosalie241/RMG/issues/521) · [Flatpak permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html) |
| Android | Direct release-signed APKs are the baseline after M4-05 qualifies native lifecycle, storage, input, audio, thermal and renderer behavior. Preserve signing identity and version ordering; verify package/ELF alignment and operation at claimed page sizes. Additional distributors require their own free publication, verification, signing/rebuild and migration assessment. [Android signing](https://developer.android.com/studio/publish/app-signing) · [16 KB pages](https://developer.android.com/guide/practices/page-sizes) · [Developer verification](https://developer.android.com/developer-verification) · [F-Droid reproducible builds](https://f-droid.org/docs/Reproducible_Builds/) |
| libretro | Qualify accepted content, frontend device and save formats, ABI and graphics negotiation in a real supported frontend. Then consider core-info and buildbot recipes within independently tested platform targets. [Core-info example](https://github.com/libretro/libretro-core-info/blob/master/mupen64plus_next_libretro.info) · [Build recipes](https://github.com/libretro/libretro-super/tree/master/recipes) |
| macOS and other packages | Keep Apple Silicon a feasibility target until actual generated-code/JIT, GPU, lifecycle and no-fee app/update behavior qualify. Developer ID/notarization is not a paid prerequisite. Explicit first-launch OS approval may be necessary. Intel/Universal builds and Homebrew casks need separate justification and maintenance. [Apple launch guidance](https://support.apple.com/en-us/102445) · [JIT entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.allow-jit) · [Homebrew Cask criteria](https://docs.brew.sh/Acceptable-Casks) |

The December 18 [preview.4 release](https://github.com/boburning/pinch64/releases/tag/v0.1.0-preview.4)
includes Windows/Linux Qt player archives and separate libretro artifacts;
Mac/Android packages and an in-app updater remain future work. The
[release procedure](DEVELOPMENT.md#preview-releases) owns current publication.
Document an
artifact's exact source, lockfiles, feature flags, target, native components,
build recipe, source/notice obligations, integrity and matched symbols. An
independent same-input, byte-identical rebuild is a separate claim from a checksum,
a signing identity or a GitHub attestation. Compare unsigned payloads when a
signer adds nonreproducible metadata, and identify exactly what was reproduced.
Use one canonical place for stable and preview artifacts and keep packages that
qualify a safe return to the prior version. Test preserving saves and all affected
preferences during update, recovery and uninstall. [Reproducible Builds definition](https://reproducible-builds.org/docs/definition/) ·
[GitHub artifact attestations](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations) ·
[PCSX2 symbols](https://github.com/PCSX2/pcsx2/releases/tag/v2.8.2) ·
[ares symbols](https://github.com/ares-emulator/ares/releases/tag/v148)

### Release and update evidence

The December 18 review used official documentation, releases and source; these
are observed designs, not hands-on qualification of each competitor. Portable
packages and installers can both support convenient updating. The package
extension alone establishes neither automatic installation nor recovery.

| Evidence | Consequence for Pinch64 |
| --- | --- |
| Gopher64 v1.2.4 checks for a desktop release and opens its download page; its checker is disabled for Flatpak, itch.io and Android. [Source](https://github.com/gopher64/gopher64/blob/v1.2.4/src/ui/gui.rs) | Distinguish notification from installation and respect each distributor's ownership. |
| RMG v0.9.1 offers Windows installed/portable and Linux AppImage paths. Its v0.7.3 runtime transition required a fresh installation in affected upgrades. [Updater](https://github.com/Rosalie241/RMG/blob/v0.9.1/Source/RMG/UserInterface/Dialog/Update/UpdateDialog.cpp) · [Transition notes](https://github.com/Rosalie241/RMG/releases/tag/v0.7.3) | Prove a real older bundle with changed/removed dependencies and existing progress, rather than only a clean install. |
| Dolphin exposes update-after-closing behavior; PCSX2 scopes Linux self-updating to AppImage and warns about snapshot compatibility; RPCS3 checks that emulation is stopped before applying. [Dolphin](https://github.com/dolphin-emu/dolphin/blob/master/Source/Core/DolphinQt/Updater.cpp) · [PCSX2](https://github.com/PCSX2/pcsx2/blob/master/pcsx2-qt/AutoUpdaterDialog.cpp) · [RPCS3](https://github.com/RPCS3/rpcs3/blob/master/rpcs3/rpcs3qt/update_manager.cpp) | Keep installation-owner and session timing explicit. Preserve ordinary progress independently of build-bound snapshots. |
| OpenEmu uses Sparkle. PPSSPP documents Android store/APK differences and signing-related reinstall friction. RetroArch separates frontend/core distribution and currently marks its Play builds outdated. [OpenEmu](https://github.com/OpenEmu/OpenEmu/blob/master/README.md) · [PPSSPP](https://www.ppsspp.org/docs/reference/how-to-update/) · [RetroArch](https://retroarch.com/platforms.html) | Reuse native machinery, establish Android signing continuity early, and assign a continuing publication owner to every advertised route. |

Velopack is the first functional Windows candidate to trial: its documented Rust,
portable/installer, static-source and AppImage facilities fit the proposed shape.
Prove whole-bundle authentication, licensing/cost fit and recovery rather than
inferring them from a hash check or supported format. Its documented Windows
locked-file behavior can terminate processes; configure and prove safe deferral
for every active player instance or reject that integration. WinSparkle is an
installer-oriented alternative, not a proven portable-bundle implementation.
Sparkle is the native Mac candidate. These engine choices are independent of
the UI toolkit; qualify future integration against the [Slint bundle](SLINT_MIGRATION.md#future-roadmap-work)
and its native resources under #41. Qt Installer Framework remains unselected.
Recheck current versions and fit before adoption.
[Velopack packaging](https://docs.velopack.io/packaging/overview) ·
[Rust integration](https://docs.velopack.io/getting-started/rust) ·
[Windows lifecycle](https://docs.velopack.io/packaging/operating-systems/windows) ·
[WinSparkle flow](https://winsparkle.org/appendix/user-experience/) ·
[Sparkle integration](https://sparkle-project.org/documentation/)

Sparkle's project-key archive signatures are separate from paid Apple publisher
identity. The no-fee app/helper path still needs actual execution and update
evidence. Android likewise permits unregistered APK distribution, but where
verification applies its advanced setup can add a waiting period and must remain
enabled for updates; the announced 2027 rollout changes the affected scope.
PackageInstaller can omit user action under documented conditions, but must handle
pending consent. A free alternative store does not guarantee a verification
exemption. Recheck these primary sources when qualifying a release rather than
promising zero prompts on every device. [Android unregistered distribution](https://developer.android.com/developer-verification/guides/open-source-app-registration) ·
[Verification FAQ](https://developer.android.com/developer-verification/guides/faq) ·
[Rollout](https://developer.android.com/blog/posts/android-developer-verification-2027) ·
[PackageInstaller](https://developer.android.com/reference/android/content/pm/PackageInstaller.SessionParams#setRequireUserAction(int))

### Launcher contracts

ES-DE, Playnite and Pegasus document passing content to a launch command.
LaunchBox is a launch-template candidate to verify at its adopted version. EmuDeck currently uses launch templates and wrappers (RMG is one
example) and a reported aspect regression shows the cost of several systems
owning config. Batocera, RetroBat and RetroDECK add package and controller
lifecycle integration. RAbbitDen documents capability checks and uses RetroArch
first. Portcove is archived and its launch-only vs lifecycle notes remain a
reference. Use one process and save ownership contract, a stable exit/error
taxonomy and optional qualified launch controls. Test normal invocation with
paths containing spaces/non-ASCII, a different working directory, read-only or
removable content and denied storage. A working process launch alone does not
qualify the guest or frontend. Distinguish the current `pinch64` headless binary
and `pinch64-desktop` diagnostic name when establishing distribution names.
[ES-DE](https://gitlab.com/es-de/emulationstation-de/-/blob/master/USERGUIDE.md#systems-configuration) ·
[Playnite](https://api.playnite.link/docs/manual/features/emulationSupport/emulationSupportOverview.html) ·
[LaunchBox user forum](https://forums.launchbox-app.com/) ·
[Pegasus](https://pegasus-frontend.org/docs/user-guide/meta-files/) ·
[EmuDeck template](https://github.com/dragoonDorise/EmuDeck/blob/d181675eb9ab43b270daf8b459d178b829258c5c/configs/steam-rom-manager/userData/parsers/optional/nintendo_64_rmg.json) ·
[EmuDeck #1809](https://github.com/dragoonDorise/EmuDeck/issues/1809) ·
[Batocera launch generators](https://github.com/batocera-linux/batocera.linux/tree/b02c0925f646394680717531c25bbe43b30b0dec/python-src/batocera-launch/batocera_launch/emulators) ·
[RetroBat N64](https://wiki.retrobat.org/systems-and-emulators/supported-game-systems/game-consoles/nintendo-game-consoles/nintendo-64) ·
[RetroDECK](https://github.com/RetroDECK/RetroDECK) ·
[RAbbitDen integrations](https://github.com/boburning/rabbitden/blob/f68b30915619d2dbe5c0f38f40562cc2fbea23cd/docs/INTEGRATIONS.md) ·
[Portcove integrations](https://github.com/boburning/portcove/blob/49d7b560a3914ce6f672c5654de82f6eb0ef49fc/docs/INTEGRATIONS.md)

## Determinism, debugging and preservation

- BizHawk's BK2 contains input and sync settings, plus optional starting state or
  save data. Gopher64 v1.2.4 has a particular BK2 input-log parser that excludes
  reset/power support. The legacy M64 format uses controller poll ordering and
  its own reset conventions. BizHawk #4537 illustrates how conflating lag,
  display frames and recorded input can break N64 workflows. Dolphin accounts
  for VI, lag, input and guest ticks independently. Specify which Pinch64
  boundary a counter measures. Test original-to-restored runs, compare actual
  rendered outputs separately and exercise a deliberate divergence. Import an
  external movie only with corresponding end-to-end evidence. [BK2 specification](https://tasvideos.org/Bizhawk/BK2Format) ·
  [Gopher64 parser](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/device/controller/bk2.rs) ·
  [M64 format](https://tasvideos.org/EmulatorResources/Mupen/M64) ·
  [Mupen64 RR-Lua](https://github.com/mupen64/mupen64-rr-lua/releases/tag/1.5.0-8) ·
  [BizHawk #4537](https://github.com/TASEmulators/BizHawk/issues/4537) ·
  [Dolphin movie counters](https://github.com/dolphin-emu/dolphin/blob/d15875a37476671217867c7f794ce903d1993493/Source/Core/Core/Movie.h#L76-L145)
- TASVideos movie and console verification rules impose evidence beyond emulator
  feature availability. Use category-specific rules for timers, accepted builds,
  hardware and game modifications. For LiveSplit, evaluate an explicit local
  read-only game/revision observation with documented timing semantics or an
  existing integration protocol. Avoid binding an autosplitter to process offsets
  in unstable Rust layouts. Test independent timing landmarks and check any
  hardware poll/replay mapping on the real device. [TASVideos rules](https://tasvideos.org/MovieRules) ·
  [Console verification](https://tasvideos.org/ConsoleVerification) ·
  [LiveSplit AutoSplitters](https://github.com/LiveSplit/LiveSplit.AutoSplitters/blob/master/README.md) ·
  [SM64 category definitions](https://www.speedrun.com/api/v1/games/sm64/categories)
- libdragon has a test ROM and emulator target, IS-Viewer debug support, and a
  GDB tool build. ares uses N64 RSP tracers and its GDB attach/continue and
  read-result history shows why actual client tests matter. `gdbstub_arch`
  supports MIPS64 registers but offers no default MIPS64 target XML. A developer
  evaluation must cover VR4300 register width, byte order, delay slots, break
  semantics and side-effect-free reads. Start with ELF and overlay-aware maps
  under the existing provenance policy, then qualify DWARF/source stepping when
  useful. MesenCE 2.2.1's step-back fix and Dolphin FIFO Player's resource-history
  requirement reinforce the need for canonical checkpoints and renderer
  dependencies even in developer tools. [libdragon test target](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/tests/Makefile#L31-L39) ·
  [libdragon debug support](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/include/debug.h#L40-L68) ·
  [ares RSP tracer](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/debugger.cpp) ·
  [ares #1778](https://github.com/ares-emulator/ares/issues/1778) ·
  [gdbstub MIPS64](https://github.com/daniel5151/gdbstub/blob/53a540d6c4e3220202b2e7354054a720d7ec759d/gdbstub_arch/src/mips/mod.rs#L39-L54) ·
  [MesenCE 2.2.1](https://github.com/nesdev-org/MesenCE/releases/tag/2.2.1) ·
  [Dolphin FIFO Player](https://github.com/dolphin-emu/dolphin/wiki/FIFO-Player-Overview)
- Compare compatibility publication models against ares's public N64 table and
  PCSX2's searchable compatibility. Keep Pinch64 status at exact revision,
  build, backend, scenario and accessory mode. PCSX2's separate `GameIndex`
  includes runtime per-game fixes. Pinch64 can publish a repository-backed
  evidence view and use a single record source for release notes and offline
  lookup while its machine fixes shared hardware behavior. [ares N64 table](https://ares-emu.net/compatibility/nintendo-nintendo-64) ·
  [PCSX2 compatibility](https://pcsx2.net/compat/) ·
  [PCSX2 GameIndex](https://github.com/PCSX2/pcsx2/blob/8173f53eccd41abf89b64aa7302441d3c71ab57f/pcsx2/Docs/GameIndex.md)

## Trust and continuity

At the baseline the headless loader caps reads before cartridge parsing, while
the desktop cartridge launch reads the entire file before the core checks its
image size. Desktop writes via a fixed sibling partial path and follows some
symlinks. M4-01 and M4-03 should make the normal host entry points enforce the
same content limits and define path authority, concurrent writing and recovery.
The Android `AtomicFile` baseline is an app-local diagnostic path with separate
framework evidence. Rust protects first-party memory safety at many boundaries.
Untrusted commands still reach GPU/native paths through a foreign interface and
resource caps and host lifecycle are still relevant. Qualified native compilation
requires execution provenance, publication, invalidation and safe fallback.
Pinch64 already has private vulnerability reporting enabled and a dependency
workflow. The audit's GitHub App could not read Dependabot alerts, so no alert
count is inferred. [Headless loader](../crates/pinch64-headless/src/main.rs) ·
[Desktop loader](../crates/pinch64-desktop/src/cartridge.rs) ·
[Desktop commit routine](../crates/pinch64-desktop/src/main.rs) ·
[Android storage](../android/app/src/main/kotlin/io/github/boburning/pinch64/Storage.kt) ·
[Security policy](../SECURITY.md)

Use focused malformed-input and transactional tests at newly exposed
boundaries. A local [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz/tree/0.13.2)
target can complement the normal tests when a parser or decoder needs more
coverage. Retain useful minimized rights-cleared corpora. Add hosted fuzzing
or process isolation only with an identified risk and sustainable cost.
[GitHub private reporting](https://docs.github.com/en/code-security/security-advisories/working-with-repository-security-advisories/configuring-private-vulnerability-reporting-for-a-repository)

Keep contributor docs, tooling and release inputs provider-independent. Use
a single open issue, evidence record and responsible integration owner for
a given outcome. Choose a releasable dependency version, keep incorporated
source and notices in the release inventory, and retain a fallback or narrow
upgrade path when a dependency's maintenance is uncertain. Read upstream
participation rules before sending anything: Gopher64 and Zelda64Recomp
explicitly restrict GenAI contributions. Pinch64's own agent policy does not
authorize contributions elsewhere. [Gopher64 contribution terms](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/README.md) ·
[Zelda64Recomp terms](https://github.com/Zelda64Recomp/Zelda64Recomp/blob/b65c482ed672258eb684ab94a4e8c8aa662615ee/README.md#L11-L13)
