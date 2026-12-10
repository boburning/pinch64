# Documentation

Start with the section for the work in front of you. The [issues](https://github.com/boburning/pinch64/issues)
and [Project #3](https://github.com/users/boburning/projects/3) hold current status
and acceptance. The [approved plan](IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages)
defines scope and stable work-package IDs. The [decision register](DECISIONS.md#register)
records accepted choices and open experiments.

| Task | Start here |
| --- | --- |
| Select, claim or resume work | [Work tracking](DEVELOPMENT.md#work-tracking-and-integration), [labels and status requests](DEVELOPMENT.md#labels-and-issue-metadata), [runner lifecycle](DEVELOPMENT.md#continuous-runner-lifecycle) |
| Build from a fresh checkout | [Build inputs](DEVELOPMENT.md#bootstrap-and-build-inputs), [portable proof](DEVELOPMENT.md#m0-proof-from-a-fresh-cloud-checkout) |
| Change CPU, translation or cache behavior | [Kernel CPU](ARCHITECTURE.md#kernel-address-error-test-profile), [TLB and caches](ARCHITECTURE.md#translation-caches-and-reservations), [execution engines](ARCHITECTURE.md#memory-code-and-execution) |
| Change boot or device behavior | [Boot](ARCHITECTURE.md#cartridge-ipl3-handoff), [cartridge bus and devices](ARCHITECTURE.md#direct-cartridge-execution-test), [device section links](ARCHITECTURE.md#modeled-machine-profiles) |
| Change renderer, host or adapter behavior | [Ownership](ARCHITECTURE.md#ownership), [graphics and restore](ARCHITECTURE.md#graphics-restore-and-persistence), [host session](ARCHITECTURE.md#cartridge-host-session), [desktop](../crates/pinch64-desktop/README.md), [libretro](../crates/pinch64-libretro/README.md), [Android](../crates/pinch64-android/README.md) |
| Play the desktop without physical controllers | [Agent control and virtual gamepads](../crates/pinch64-desktop/README.md#agent-control), [desktop input scripts](../crates/pinch64-desktop/README.md#automation) |
| Reproduce a failure or design validation | [Diagnostic cases](../cases/README.md), [cartridge boot](TESTING.md#cold-cartridge-boot-diagnostic), [nemu64-test baseline](../conformance/nemu64-test/README.md), [independent expectations](TESTING.md#evidence-and-independent-expectations), [host evidence scope](TESTING.md#current-host-verification-scope) |
| Make agents control and test a session | [Agent testing roadmap and owners](AGENT_TESTING.md), [qualification](TESTING.md#agent-control-and-reproduction-qualification), [D20 staging](DECISIONS.md#d20-delivery-boundaries) |
| Plan automatic hardware selection | [Shared launch contract](ARCHITECTURE.md#automatic-hardware-configuration), [research and evidence](HARDWARE_RESEARCH.md), [qualification](TESTING.md#automatic-hardware-qualification) |
| Research or add a peripheral | [Hardware inventory](PERIPHERALS.md), [shared machine and host contracts](ARCHITECTURE.md#peripheral-state-and-host-boundaries), [qualification](TESTING.md#peripheral-qualification), [virtual gamepad](../tools/virtual-gamepad/README.md) |
| Measure or improve emulation speed | [Benchmark cartridges, comparison and profiling](../tools/bench/README.md), [measurement evidence](TESTING.md#measurement-and-control-evidence) |
| Investigate a cartridge with upstream research | [Source and trace workflow](TESTING.md#decompilation-assisted-diagnostics), [ecosystem research](ECOSYSTEM.md), [research provenance](DEPENDENCIES.md#research-data-and-generated-artifacts) |
| Develop shared analysis, recompilation or native services | [Unified execution sequence](IMPLEMENTATION_PLAN.md#unified-execution-delivery), [D29/D30 direction](DECISIONS.md#d29-delivery-boundaries), [native ownership](ARCHITECTURE.md#native-specialization-and-services), [qualification](TESTING.md#shared-execution-and-native-qualification) |
| Plan or qualify multiplayer | [Multiplayer contract](MULTIPLAYER.md), [audit and dependency research](MULTIPLAYER_RESEARCH.md), [qualification](TESTING.md#multiplayer-qualification) |
| Plan player features or external integrations | [Product roadmap](PRODUCT_ROADMAP.md), [product research](PRODUCT_RESEARCH.md), [content and progress](ARCHITECTURE.md#content-progress-and-external-consumers), [trust boundaries](ARCHITECTURE.md#untrusted-inputs-and-recoverable-failures) |
| Build or qualify the product frontend | [Frontend direction and stages](FRONTEND.md), [UI ownership](ARCHITECTURE.md#standalone-ui-and-presentation), [integration qualification](TESTING.md#frontend-integration-qualification) |
| Source or deliver library artwork | [Production sources and stages](ARTWORK.md), [content ownership](ARCHITECTURE.md#content-progress-and-external-consumers), [artwork qualification](TESTING.md#artwork-and-catalog-qualification) |
| Plan or deliver emulator enhancements | [Enhancement scope and owners](ENHANCEMENTS.md), [shared ownership](ARCHITECTURE.md#enhancement-ownership), [qualification](TESTING.md#enhancement-qualification) |
| Audit automatic player behavior | [Joey64 sources and dispositions](JOEY64_RESEARCH.md), [automation contract](ARCHITECTURE.md#automatic-player-decisions), [qualification](TESTING.md#automatic-behavior-qualification) |
| Review the December 9 strategic audit | [Dated assessment, scores and risks](audits/2026-12-09-roadmap.md), [near-term evidence](IMPLEMENTATION_PLAN.md#near-term-evidence-and-parallel-work) |
| Qualify gameplay or a release | [Compatibility evidence](TESTING.md#compatibility-and-regressions), [player measurements](TESTING.md#player-experience-measurement-and-release-budgets), [beta gates](IMPLEMENTATION_PLAN.md#11-beta-acceptance-criteria) |
| Review or deliver a change | [Independent review](DEVELOPMENT.md#independent-review), [CI and merge](DEVELOPMENT.md#ci-and-merge-contract), [post-merge verification](DEVELOPMENT.md#complete-a-merged-pr) |
| Change dependencies, fixtures or generated inputs | [Selection and reuse](DEPENDENCIES.md#agent-workflow), [provenance and updates](DEPENDENCIES.md#versions-provenance-and-patches), [paraLLEl-RDP generated shader](../crates/pinch64-rdp/generated/README.md) |

[AGENTS.md](../AGENTS.md) is the shared agent entry point.
[CONTRIBUTING.md](../CONTRIBUTING.md) covers contribution and publication rules.
