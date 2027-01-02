# Documentation

Search by task or subsystem, e.g. `git grep -in 'SP DMA' -- docs/README.md`.
Find a specific section with `git grep -ni '^#.*Slint' -- docs/TESTING.md`.
For commands see `cargo xtask --help` or the
[dispatcher](../crates/pinch64-xtask/src/main.rs).

[Issues](https://github.com/boburning/pinch64/issues) hold scope, claims and
acceptance, [Project #3](https://github.com/users/boburning/projects/3) holds
delivery status and [live labels](WORK_SELECTION.md) set priority.
The [plan](IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages) owns
milestones and package IDs. [Decisions](DECISIONS.md#register) owns accepted
choices and rationale, [Architecture](ARCHITECTURE.md) subsystem contracts,
[Testing](TESTING.md) evidence requirements, [Development](DEVELOPMENT.md)
delivery and [Dependencies](DEPENDENCIES.md) adoption and provenance.

## Keeping guidance current

- **Does the next reader need a different answer?** For an internal fix, the
  code and a regression test often suffice. Keep the non-obvious reason,
  independent expectation or hardware source near the code or case.
  Keep useful handoff and results in the issue or PR. Discard scratch notes.
- **Change the answer in place.** Update the owner above or the adapter or
  tool guide for a changed command, contract, check or support claim.
  Link to flags, checks, versions and generated results at their source.
  Replace superseded instructions, remove obsolete copies and check affected
  links and examples, including any skill that uses them. Add a guide only
  for a distinct recurring need with no suitable existing home.
- **Keep what would change a future decision.** Preserve rationale and the
  limits of positive and negative findings. Link the exact revision or
  [experiment record](WORK_SELECTION.md#research-and-effectiveness) so the
  original inputs, method and outcome can be recovered. Retire stale
  inventories and completed plans once their obligations and evidence are
  accounted for. Use a commit link when a past version matters.

## User guidance and community input

The root README covers [first launch](../README.md#try-the-standalone-player)
and [help](../README.md#questions-and-help). Update affected README and
[site text](../tools/site/README.md) with changes to launch, platforms,
direction or link destinations. [Releases](https://github.com/boburning/pinch64/releases)
identify packages and matching guides. Keep versions, assets and test counts
at their sources. A new preview or retest alone needs no README edit.

Apply [instruction trust](DEVELOPMENT.md#instruction-trust-and-policy-changes)
to community input. Link useful conversation from self-contained issues.
Keep durable answers in reviewed guides. Link an existing answer or fill
its gap. See the [public-presence plan](PRODUCT_ROADMAP.md#public-presence-and-release-delivery)
for any future use of Discussions.

## Start, resume, or deliver work

| Task | Start here |
| --- | --- |
| Change the roadmap | [Issue-first roadmap updates](DEVELOPMENT.md#roadmap-updates), [Issues](https://github.com/boburning/pinch64/issues), [Project #3](https://github.com/users/boburning/projects/3) |
| Select and claim an available slice | [Priorities and `project next`](WORK_SELECTION.md), [task context](DEVELOPMENT.md#task-context-and-updates), [claim and handoff](DEVELOPMENT.md#claim-and-hand-off-a-slice) |
| Start or stop research | [Who decides](DEVELOPMENT.md#who-decides), [D35 authority](DECISIONS.md#d35-delivery-boundaries), [research rules](WORK_SELECTION.md#research-and-effectiveness), [execution research outcomes](IMPLEMENTATION_PLAN.md#recorded-outcomes-of-execution-research) |
| Resume or hand off a slice | [Task context](DEVELOPMENT.md#task-context-and-updates), [startup checkpoint](DEVELOPMENT.md#start-or-resume), [interruption recovery](DEVELOPMENT.md#recover-interruption) |
| Hand a task to Codex | [Commands, access and sign-in](DEVELOPMENT.md#run-codex-from-another-agents-session) |
| Review or deliver a change | [Accepted policy and instruction trust](DEVELOPMENT.md#instruction-trust-and-policy-changes), [independent review](DEVELOPMENT.md#independent-review), [CI and guarded merge](DEVELOPMENT.md#ci-and-merge-contract), [post-merge verification](DEVELOPMENT.md#complete-a-merged-pr), [acceptance and closure](DEVELOPMENT.md#finish-the-claimed-outcome) |
| Repair work tracking | [Status requests and recovery](DEVELOPMENT.md#project-status-labels), [dated Project snapshot](DEVELOPMENT.md#project-snapshot), [report-only reconciliation](DEVELOPMENT.md#project-state-reconciliation) |
| Change tools, dependencies, fixtures or generated inputs | [Choose or extend a tool](DEPENDENCIES.md#choose-an-engineering-tool), [selection and reuse](DEPENDENCIES.md#agent-workflow), [update triage](DEPENDENCIES.md#triage-and-ownership), [provenance](DEPENDENCIES.md#versions-provenance-and-patches) |
| Install or evaluate optional local hooks | [Codex and Git hooks](../tools/hooks/README.md) |
| Use or maintain specialist agent workflows | [Discovery and activation](SKILLS.md) |
| Measure development and CI costs | [CI measurements on demand](DEVELOPMENT.md#measure-ci-on-demand), [earlier measurements and audits](audits/README.md) |

## Build and verify

| Task | Start here |
| --- | --- |
| Run local checks or inspect CI | [Developer commands](DEVELOPMENT.md#developer-commands), [check selection](DEVELOPMENT.md#check-selection), [executable coverage](DEVELOPMENT.md#preserving-executable-coverage) |
| Run a diagnostic from a fresh checkout | [Headless smoke test](DEVELOPMENT.md#bootstrap-and-build-inputs), [case guide and negative control](../cases/README.md), [M0 cloud proof](DEVELOPMENT.md#m0-proof-from-a-fresh-cloud-checkout) |
| Reproduce a CPU or cartridge failure | [Test selection](TESTING.md#choose-the-smallest-useful-boundary), [reference stepping and image inspection](REFERENCE_DIAGNOSTICS.md), [GDB remote](REFERENCE_DIAGNOSTICS.md#gdb-remote), [cold boot](TESTING.md#cold-cartridge-boot-diagnostic), [nemu64-test](../conformance/nemu64-test/README.md) |
| Resume a multi-image comparison or conformance walk | [Reuse matched headless comparisons](../tools/bench/README.md#resume-a-headless-comparison), [nemu64-test skips](../conformance/nemu64-test/README.md#outputs-and-resume) |
| Identify a cartridge or survey compatibility | [Raw image and canonical SHA-256](REFERENCE_DIAGNOSTICS.md#cartridge-image-inspection), [No-Intro](../tools/bench/README.md#check-one-cartridge-against-no-intro), [private survey](../tools/bench/README.md#survey-a-private-collection), [evidence levels](TESTING.md#compatibility-evidence-levels) |
| Prove generated RSP code ran | [RSP issue attribution](TESTING.md#rsp-issue-attribution), [ordinary headless fields](TESTING.md#headless-cartridge-field-runs) |
| Reproduce renderer or SDL diagnostic behavior | [Vulkan fixtures](DEVELOPMENT.md#parallel-rdp-fixtures), [desktop input scripts](../crates/pinch64-desktop/README.md#automation), [desktop control](../crates/pinch64-desktop/README.md#agent-control) |
| Inspect or exercise the Slint player's controls | [Development MCP and live preview](TESTING.md#inspect-the-slint-player), [semantic and native qualification](TESTING.md#frontend-integration-qualification) |
| Check a Start or stick control | [Archived opening and setup](../tools/bench/README.md#probe-one-archived-super-mario-64-opening), [castle movement](../tools/bench/README.md#check-castle-movement) and [frozen comparisons](../tools/bench/README.md#compare-a-frozen-run) |
| Read or export a Controller Pak or Game Boy save | [Inputs, new files and failures](TESTING.md#controller-pak-and-game-boy-files) |
| Script a route and capture fields | [Headless fields](TESTING.md#headless-cartridge-field-runs), [shots and output paths](TESTING.md#shots-and-output-paths), [state files](TESTING.md#state-files), [input script format](../crates/pinch64-desktop/README.md#automation) |
| Compare timing or audio across machines | [Routes of `cartridge run`](TESTING.md#routes), [action timing](../tools/bench/README.md#compare-one-route-on-two-machines), [audio frame count](../tools/bench/README.md#compare-audio-in-play). |
| Start a scene from a save | [Save-seeded scenes](TESTING.md#save-seeded-scenes), [source reference](SAVE_FIXTURES.md), [cartridge-run inputs](TESTING.md#headless-cartridge-field-runs) |
| Compare speed or profile a bottleneck | [Cartridges](../tools/bench/README.md#cartridges), [compare builds](../tools/bench/README.md#compare-builds), [profile](../tools/bench/README.md#profile), [paired intervals](../tools/bench/README.md#read-paired-rounds-with-their-interval), [instruction counts](../tools/bench/README.md#count-instructions-before-a-device-run), [measurement evidence](TESTING.md#measurement-and-control-evidence) |
| Build or check an installed package | [Desktop](../tools/package/README.md#build-the-desktop-player), [`check-player`](../tools/package/README.md#verify-the-installed-player), [libretro core](../tools/package/README.md#libretro-core) |
| Maintain the public site and download presentation | [Sources, local build and publication](../tools/site/README.md) |
| Qualify gameplay or a release | [Host scope](TESTING.md#current-host-verification-scope), [compatibility inventory](compatibility.json), [evidence levels](TESTING.md#compatibility-evidence-levels), [player measures](TESTING.md#player-experience-measurement-and-release-budgets), [beta acceptance](IMPLEMENTATION_PLAN.md#11-beta-acceptance-criteria) |

## Find the affected subsystem

| Task | Start here |
| --- | --- |
| Change CPU, translation or cache behavior | [Kernel CPU](ARCHITECTURE.md#kernel-address-error-test-profile), [TLB and caches](ARCHITECTURE.md#translation-caches-and-reservations), [execution engines](ARCHITECTURE.md#memory-code-and-execution) |
| Trace SP DMA timing | [Measured and inferred timing](ARCHITECTURE.md#sp-dma-timing), [implementation](../crates/pinch64-core/src/sp_dma.rs), [focused tests and public fixtures](TESTING.md#sp-dma-timing) |
| Change boot or device behavior | [Boot](ARCHITECTURE.md#cartridge-ipl3-handoff), [supported boot variants](ARCHITECTURE.md#supported-cartridge-boot-variants), [cartridge bus and devices](ARCHITECTURE.md#direct-cartridge-execution-test), [device section links](ARCHITECTURE.md#modeled-machine-profiles) |
| Change a renderer, host or adapter | [Ownership](ARCHITECTURE.md#ownership), [graphics and restore](ARCHITECTURE.md#graphics-restore-and-persistence), [host session](ARCHITECTURE.md#cartridge-host-session), [desktop](../crates/pinch64-desktop/README.md), [libretro](../crates/pinch64-libretro/README.md), [Android](../crates/pinch64-android/README.md) |
| Evaluate renderer and platform portability | [Graphics strategy and stage owners](GRAPHICS_STRATEGY.md), [qualification](TESTING.md#graphics-portability-qualification) |
| Automate a session | [Choose an existing interface](AGENT_TESTING.md#choose-an-existing-interface), [agent testing](AGENT_TESTING.md), [qualification](TESTING.md#agent-control-and-reproduction-qualification), [D20 staging](DECISIONS.md#d20-delivery-boundaries) |
| Plan automatic hardware selection | [Shared launch contract](ARCHITECTURE.md#automatic-hardware-configuration), [research and evidence](HARDWARE_RESEARCH.md), [qualification](TESTING.md#automatic-hardware-qualification) |
| Research or add a peripheral | [Hardware inventory](PERIPHERALS.md), [shared machine and host contracts](ARCHITECTURE.md#peripheral-state-and-host-boundaries), [qualification](TESTING.md#peripheral-qualification), [virtual gamepad](../tools/virtual-gamepad/README.md) |
| Investigate a cartridge with upstream research | [Source and trace workflow](TESTING.md#decompilation-assisted-diagnostics), [ecosystem research](ECOSYSTEM.md), [research provenance](DEPENDENCIES.md#research-data-and-generated-artifacts) |
| Compare implementations | [Findings](ECOSYSTEM.md#comparative-engineering-findings), [beta comparisons](ECOSYSTEM.md#executed-comparisons-for-beta), [current experiments](IMPLEMENTATION_PLAN.md#comparative-engineering-follow-through), [prior art](DEVELOPMENT.md#evidence-first-work) |
| Develop shared analysis, recompilation or native services | [Unified execution sequence](IMPLEMENTATION_PLAN.md#unified-execution-delivery), [D29](DECISIONS.md#d29-delivery-boundaries), [D30](DECISIONS.md#d30-delivery-boundaries), [native ownership](ARCHITECTURE.md#native-specialization-and-services), [qualification](TESTING.md#shared-execution-and-native-qualification) |
| Advance generalized whole-game execution | [Research and capabilities](EXECUTION_STRATEGY.md), [owners](IMPLEMENTATION_PLAN.md#generalized-whole-game-progression), [prior outcomes](IMPLEMENTATION_PLAN.md#recorded-outcomes-of-execution-research), [measurement](TESTING.md#whole-game-execution-qualification) |
| Plan or qualify multiplayer | [Multiplayer contract](MULTIPLAYER.md), [audit and dependency research](MULTIPLAYER_RESEARCH.md), [qualification](TESTING.md#multiplayer-qualification) |
| Plan player features or external integrations | [Product roadmap](PRODUCT_ROADMAP.md), [product research](PRODUCT_RESEARCH.md), [content and progress](ARCHITECTURE.md#content-progress-and-external-consumers), [trust boundaries](ARCHITECTURE.md#untrusted-inputs-and-recoverable-failures) |
| Implement or qualify the product frontend | [Desktop setup](../crates/pinch64-slint/README.md#build-from-source), [controls](../crates/pinch64-slint/README.md#controls), [frontend stages](FRONTEND.md), [evidence and qualification](TESTING.md#frontend-integration-qualification) |
| Source or deliver library artwork | [Production sources and stages](ARTWORK.md), [content ownership](ARCHITECTURE.md#content-progress-and-external-consumers), [artwork qualification](TESTING.md#artwork-and-catalog-qualification) |
| Plan or deliver emulator enhancements | [Enhancement scope and owners](ENHANCEMENTS.md), [shared ownership](ARCHITECTURE.md#enhancement-ownership), [qualification](TESTING.md#enhancement-qualification) |
| Audit automatic player behavior | [Joey64 sources and dispositions](JOEY64_RESEARCH.md), [automation contract](ARCHITECTURE.md#automatic-player-decisions), [qualification](TESTING.md#automatic-behavior-qualification) |
| Bring up a game or diagnose a native build | [D33](DECISIONS.md#d33-delivery-boundaries), [current main route](DECISIONS.md#december-31-automatic-compilation-is-the-current-main-route), [catalogue scope](DECISIONS.md#december-27-catalogue-scope), [cost and working rules](DECISIONS.md#december-28-speed-direction-for-native-builds), [clock and Phase A symptoms](audits/2026-12-26-bring-up-guide.md), [current map tools](../tools/bench/README.md#build-a-code-map-from-retire-records), [hybrid evidence](EXECUTION_STRATEGY.md#hybrid-with-the-games-own-kernel) |
| Find player and libretro engine defaults | [D34 defaults and exact fallback](DECISIONS.md#d34-delivery-boundaries), [release conditions](DECISIONS.md#condition-for-switching-it-on), [fast engine](ARCHITECTURE.md#fast-engine) |
| Find an experiment or audit | [Dated evidence by topic](audits/README.md), [architecture study and behavior catalogue](spec/README.md), [accepted decisions](DECISIONS.md#register) |

## Find an implementation

| Task | Source owner | Verification entry |
| --- | --- | --- |
| CPU instruction or engine | [Machine loop](../crates/pinch64-core/src/reference.rs), [lockstep IR](../crates/pinch64-core/src/integer_ir.rs), [fast engine](../crates/pinch64-core/src/reference/fast.rs) | [Shared execution and native qualification](TESTING.md#shared-execution-and-native-qualification) |
| AI, SI, Controller Paks or VI | [m1.rs](../crates/pinch64-core/src/m1.rs) exports shared types. [Cartridge VI](../crates/pinch64-core/src/vi.rs) and [direct-load diagnostic VI](../crates/pinch64-core/src/m1/vi.rs) have different roles | [Peripheral qualification](TESTING.md#peripheral-qualification) |
| Snapshot or game save | [Fields and restore](../crates/pinch64-core/src/diagnostic.rs), [encoding](../crates/pinch64-core/src/snapshot.rs), [tag version rule](DECISIONS.md#d31-delivery-boundaries), [host storage](../crates/pinch64-host/src/storage.rs), [standalone progress](../crates/pinch64-player/src/progress.rs), [libretro saves](../crates/pinch64-libretro/src/save.rs) | [Snapshot byte tests](../crates/pinch64-core/tests/snapshot_bytes.rs), [ordinary-save recovery](TESTING.md#ordinary-save-recovery-journey) |
| RDP renderer handoff | [Core commands and completion](../crates/pinch64-core/src/dp.rs), [host exchange](../crates/pinch64-host/src/render.rs), [Vulkan backend](../crates/pinch64-rdp/src/lib.rs) | [Graphics portability qualification](TESTING.md#graphics-portability-qualification) |
| Interpret a player report or inspect a profile | [Report](../crates/pinch64-player/README.md#reading-a-desktop-report), [local profile](../crates/pinch64-player/README.md#local-profile), [report producer](../crates/pinch64-slint/src/report.rs) | [Producer checks](../crates/pinch64-slint/src/report/tests.rs), [comparison tests](../crates/pinch64-bench/src/player/tests.rs) |
| Trace a desktop action through Slint | [Window](../crates/pinch64-slint/ui/app-window.slint), [desktop events](../crates/pinch64-slint/src/app.rs), [player service](../crates/pinch64-player/src/player.rs) | [Frontend qualification](TESTING.md#frontend-integration-qualification), [UI tests](../crates/pinch64-slint/src/surface_tests.rs) |
| Inspect or replay code | [Record options](TESTING.md#code-recording) feed [code records](../crates/pinch64-core/src/code_record.rs) and [diagnostic replay](../crates/pinch64-core/src/code_replay.rs). [`code-origin`](../crates/pinch64-program/src/origin.rs) compares fills, loads and cartridge bytes. | [Source and trace workflow](TESTING.md#decompilation-assisted-diagnostics), [code-origin tool](../tools/bench/README.md#classify-where-fetched-code-came-from) |
| Program preparation and code coverage | [Retire recording](TESTING.md#retirement-records) uses the [core observer](../crates/pinch64-core/src/retire_record.rs). [`pinch64-program`](../crates/pinch64-program/src/lib.rs) owns `cargo xtask program --help`, maps, scoring and native plans. | [Reader rules](../tools/bench/README.md#measure-the-share-of-a-run-inside-a-code-map), [builder rules](../tools/bench/README.md#build-a-code-map-from-retire-records), [key check](../tools/bench/README.md#check-a-code-map-against-a-decompilation-key), [explorer](../tools/bench/README.md#explore-a-cartridge-from-snapshots), [derived images](../tools/bench/README.md#derive-an-image-from-guest-memory), [cheats for another version](../tools/bench/README.md#carry-a-cheat-file-to-another-version), [code maps for another version](../tools/bench/README.md#carry-a-code-map-to-another-version), [authored control](../crates/pinch64-headless/tests/cartridge_run/retire.rs) |
| Local CPU fallback | [Private capture and trusted run](../tools/bench/README.md#save-a-private-cpu-fallback-record) | [Rebuild and compare](../tools/bench/README.md#rebuild-a-map-from-fallback), [public native check](../crates/pinch64-program/tests/native/rebuild.rs) |
| Plan or test native CPU functions | [Learn a cartridge](../tools/bench/README.md#learn-a-cartridge-with-one-command) or [while it runs](../tools/bench/README.md#learn-while-a-cartridge-runs), [plan from a map](../tools/bench/README.md#write-a-native-function-plan) | [Headless compiler](../tools/bench/README.md#compile-a-native-function-plan), [retirement on Linux x86-64 or Arm64](../tools/bench/README.md#check-retirement-in-generated-cpu-functions) |
| Check the research CPU interpreter | [Word execution and limits](../tools/bench/README.md#check-the-headless-cpu-interpreter) | [Headless cases](../research/pinch64-hybrid/src/cpu_tests.rs) |
| Check the research RSP interpreter | [Live IMEM, word budgets and limits](../tools/bench/README.md#check-the-headless-rsp-interpreter) | [Headless cases](../research/pinch64-hybrid/src/rsp_tests.rs) |
| Check compiled research RSP regions | [Preparation, execution and fallback](../tools/bench/README.md#check-compiled-rsp-regions), [cartridge scheduling and restore](../tools/bench/README.md#check-prepared-rsp-code-in-a-cartridge) | [Region cases](../research/pinch64-hybrid/src/rsp_tests/regions.rs), [cartridge cases](../research/pinch64-hybrid/src/cartridge_tests/rsp/regions.rs) |
| Check guest time in the research interpreters | [CPU and RSP burst timing](../tools/bench/README.md#check-guest-time-for-interpreted-bursts) | [Request cuts and clock tests](../research/pinch64-hybrid/src/cpu_tests/timing.rs) |
| Research CPU handoff in a kernel | [Entry, reference steps and limits](../tools/bench/README.md#check-the-research-cpu-handoff) | [Headless handoff cases](../research/pinch64-hybrid/src/kernel_tests.rs) |
| Research CPU position in a cartridge | [Takeover](../tools/bench/README.md#check-the-cartridge-cpu-handoff), [retirements and faults](../tools/bench/README.md#check-the-cartridge-cpu-position), [rewind](../tools/bench/README.md#check-cartridge-continuation) | [Position cases](../research/pinch64-hybrid/src/cartridge_tests/position.rs) |
| Research state at VI fields | [Replay checkpoints and limits](../tools/bench/README.md#check-cartridge-replay-boundaries) | [Cartridge cases](../research/pinch64-hybrid/src/cartridge_tests/checkpoint.rs), [isolated changes](../research/pinch64-hybrid/machine/src/checkpoint/tests.rs) |
| Research cartridge CPU inputs | [Bus events, integrity and privacy](../tools/bench/README.md#record-research-cartridge-cpu-inputs) | [Device cases](../research/pinch64-hybrid/src/cartridge_tests/bus.rs), [identity controls](../research/pinch64-hybrid/src/cartridge_tests/bus/identity.rs) |
| Research CPU replay without devices | [Inputs, execution and limits](../tools/bench/README.md#replay-the-research-cpu-without-devices) | [First divergence and checkpoint cases](../research/pinch64-hybrid/machine/src/bus/stream/tests/replay.rs) |
| Reproduce gameplay with an archived TAS | [Inspect and replay a pinned M64](../crates/pinch64-bench/src/m64.rs) or check the [SM64 opening and castle approach](../crates/pinch64-bench/src/sm64.rs). [Poll input](../crates/pinch64-headless/src/run/poll_input.rs) verifies replies per request | [TAS control and comparison](../tools/bench/README.md#test-gameplay-with-a-tas-recording), [offline tests](../crates/pinch64-bench/src/m64/tests.rs) |

[Agent entry point](../AGENTS.md) · [Contributing](../CONTRIBUTING.md) · [Shader regeneration and provenance](../crates/pinch64-rdp/generated/README.md)
