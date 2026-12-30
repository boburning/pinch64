# Build-versus-adopt follow-through — December 18, 2026

**Qt-specific follow-through superseded — December 18, 2026.** The approved
[Slint routing](../SLINT_MIGRATION.md#future-roadmap-work) replaces the future Qt
direction in R10, R13, R14 and R16 below. R13's proposed application Qt ABI
generation task is retired in favor of typed Rust interfaces. New presenter,
platform-service and package work targets Slint under the existing owners;
Qt measurements and published-source obligations keep their original scope.
The original finding rows and results remain intact as a dated record.

This record reconciles the 31 findings from the source review at
[`2b9178c`](https://github.com/boburning/pinch64/tree/2b9178c420150c5a09bb213c8cfa86eab9502278)
with the repository at
[`85aa88d`](https://github.com/boburning/pinch64/tree/85aa88d27f91daf1ded4460ec579d1b97fa1c98a)
and the existing issue scopes on December 18. The linked subsystem guides own
accepted behavior; issues and [Project #3](https://github.com/users/boburning/projects/3)
own live work and evidence. This is a dated disposition, not another roadmap.

**This delivery** identifies the two immediate changes. **Conditional** records
a trigger and bounded comparison in the existing owner. **Covered** needs no
additional task. **Retain** keeps the current division of responsibility; its
revisit condition is evidence of a concrete gap. Source inspection alone proves
neither a performance gain nor an ABI defect.

| Finding | Disposition | Result or existing owner |
| --- | --- | --- |
| R01 · Paired benchmark summaries | This delivery | Add explicit-baseline paired summaries to the [existing harness](../../tools/bench/README.md) under [#10](https://github.com/boburning/pinch64/issues/10), preserving raw observations and best-time output. This improves interpretation, not emulator speed. |
| R02 · First-beta task wording | This delivery | Align the [smooth-play row](../IMPLEMENTATION_PLAN.md#near-term-evidence-and-parallel-work) with D32: fixed native 1×; Auto remains [#1520](https://github.com/boburning/pinch64/issues/1520). |
| R03 · Compiler scratch reuse | Conditional | [#10's compile-cost trial](../IMPLEMENTATION_PLAN.md#cpu-and-native-execution) starts only if compilation is material. Compare one path; preserve each module's code ownership, failure cleanup, memory bounds and ordinary continuation. No saving is established. |
| R04 · Common blocks before more recognizers | Conditional | [#3/#10's common-path comparison](../EXECUTION_STRATEGY.md#pinch64-architectural-assessment) precedes the next new recognizer. Retain each productive path until the common path proves it redundant, including intermediate effects and a withheld game-engine workload. |
| R05 · Machine, CPU/RSP and host compiler | Retain | Keep the [shared machine and compiler lifetime](../ARCHITECTURE.md#shared-compiler-and-code-lifetime), distinct CPU/RSP semantics and Cranelift. Existing native acceptances stay closed; comparators do not become substitute machine owners. |
| R06 · APFloat and guest square root | Retain | Keep [APFloat with guest policy](../DEPENDENCIES.md#first-cop1-numerical-runtime-use) and integer-derived square root. A measured arithmetic gap can justify a focused comparison; no second runtime is scheduled. |
| R07 · Persistent code and preparation | Covered | [M3-08/09](../IMPLEMENTATION_PLAN.md#persistent-compiled-code-and-optional-precompilation), [#6](https://github.com/boburning/pinch64/issues/6) and [#7](https://github.com/boburning/pinch64/issues/7) already gate work on useful cost and safe lifetime. Reuse compiler facilities before custom artifact serialization; keep ordinary uncached play. |
| R08 · Program facts and native services | Covered | [D29/D30 staging](../IMPLEMENTATION_PLAN.md#program-understanding-and-native-services) requires an actual consumer and separates substitutions from descriptive facts. [#1553](https://github.com/boburning/pinch64/pull/1553) already added a scoped local-ELF diagnostic; it does not establish native-service or port acceptance. |
| R09 · Snapshot serialization | Retain | [D31 in the decision register](../DECISIONS.md#register) and the [codec](../../crates/pinch64-core/src/snapshot.rs) explicitly bind snapshots to the core build. Revisit semantic/schema validation for a real cross-version or untrusted-input consumer. |
| R10 · Renderer and Qt frame transfer | Covered | Keep paraLLEl-RDP and the [measured native-image trigger](../GRAPHICS_STRATEGY.md#frontend-entry-points). [#370](https://github.com/boburning/pinch64/issues/370) already records scoped transfer evidence and its decision against a sharing probe for that scope. |
| R11 · Shared audio conversion | Conditional | Retain the converter. [#11's comparison](../IMPLEMENTATION_PLAN.md#audio) needs a quality, latency or recurring maintenance problem and checks SDL ratio/queued-consumption semantics while preserving libretro and guest PCM/time. |
| R12 · SDL patches and build takeover | Covered | Clarify the [existing removal condition](../DEPENDENCIES.md#toolchain-and-inputs-outside-cargo): qualify each unpatched upstream failure case separately; retire staging, `no-link` and the custom takeover only when neither correction is needed. |
| R13 · Qt ABI declarations | Conditional | Future [#370 maintenance compares generation with compiled layout checks](../IMPLEMENTATION_PLAN.md#desktop-android-and-libretro) at a substantial expansion; completed and in-flight player work acquires no new gate. No ABI bug is proved. Require stale-declaration detection and retain one declaration authority if generation wins. |
| R14 · Qt and native platform services | Covered | Keep the [Qt/frontend stages](../FRONTEND.md#delivery-through-existing-work-packages). Translation, Android lifecycle and later Mac claims stay with their existing platform owners and actual consumers; [#1552](https://github.com/boburning/pinch64/pull/1552) already delivered system contrast behavior. |
| R15 · Settings and durable storage | Retain | Keep shared [settings](../../crates/pinch64-sdl/src/bindings.rs) and [conflict-aware persistence](../../crates/pinch64-host/src/storage.rs). Revisit only for a concrete durability/platform need; UI-only state must not become a second progress/settings authority. |
| R16 · Package verification | Covered | Keep [Cargo/CMake/Qt deployment and package checks](../../tools/package/README.md). [#1549](https://github.com/boburning/pinch64/pull/1549) already changed Windows ZIP launch; future AppImage wraps the same qualified inputs and installed-artifact proof. |
| R17 · Maintained updater proof | Covered | [#41's package/updater plan](../IMPLEMENTATION_PLAN.md#package-and-updater-qualification) already specifies a real Windows old/new pair, one Linux route, authenticity, shutdown, recovery, newest progress and offline launch. No second updater initiative or beta gate is needed. |
| R18 · Catalog identity and evidence | Retain | Keep the [shared catalog parser](../../crates/pinch64-catalog/src/lib.rs), pinned provenance and separate exact identity, edition grouping and compatibility claims under [#39](https://github.com/boburning/pinch64/issues/39). Catalog membership supplies neither gameplay proof nor content rights. |
| R19 · Hardware-table readers | Retain | [#34's constrained readers](../DEPENDENCIES.md#candidates-at-their-first-use) remain. Repeated drift/maintenance or another real consumer can justify a one-table structured-source trial; preserve choices, rejection checks and fingerprints. |
| R20 · Static compatibility site | Retain | Keep the [static builder and semantic validators](../../tools/site/README.md) under [#1242](https://github.com/boburning/pinch64/issues/1242). Actual presentation needs may justify focused changes; no backend or framework replacement is scheduled. |
| R21 · Local index and save import | Conditional | [M6-19 / #419](../IMPLEMENTATION_PLAN.md#m6--enhancement-and-hardware-expansion) evaluates SQLite only for an actual query/transaction need; the index stays disposable. [#1557](https://github.com/boburning/pinch64/pull/1557) and [#1558](https://github.com/boburning/pinch64/pull/1558) already delivered specific Project64/Pak import work; retain format-specific proof and originals. |
| R22 · CI waiting and worktree checks | Retain | Keep [one wait owner](../DEVELOPMENT.md#wait-for-ci) and the [cleanup verifier](../DEVELOPMENT.md#verify-worktree-cleanup) around GitHub/Git. An absence receipt does not authorize deleting someone else's work; no scheduler or cleanup daemon is needed. |
| R23 · CI selection and test runner | Retain | Keep the [fail-closed selector](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/ci/select_checks.py), `Required` and full main coverage. A runner change needs a demonstrated bottleneck and equivalent checks; no broader skips are introduced. |
| R24 · Optional hooks | Retain | [#1388's hooks](../../tools/hooks/README.md) remain optional and advisory, with ordinary commands available. Reduce them for observed maintenance/false-positive cost; do not infer unqualified Windows, Mac or cloud support. |
| R25 · Dependency guidance and skills | Retain | Use the [existing selection workflow](../DEPENDENCIES.md#agent-workflow) and [portable skills](../SKILLS.md). Record consequential choices in their ordinary issue/PR; [#641](https://github.com/boburning/pinch64/issues/641) retains discovery qualification. No new audit system is needed. |
| R26 · Public tests and narrow adapters | Retain | Keep Proptest, public conformance/replay inputs and [independent expectations](../TESTING.md#evidence-and-independent-expectations). Focused adapters remain useful; helper-test success cannot replace gameplay/semantic evidence. |
| R27 · Dependency updates and supply chain | Retain | Keep [one update owner and existing checks](../DEPENDENCIES.md#triage-and-ownership) under [#43](https://github.com/boburning/pinch64/issues/43). Add tooling only for an observed gap, preserving review and resolved native-input obligations. |
| R28 · Hashes and archive integration | Retain | Keep maintained codecs/hashes and [bounded ZIP policy](../DEPENDENCIES.md#standalone-zip-loading). Reassess unstable APIs on an actual update; [#590](https://github.com/boburning/pinch64/issues/590) keeps broader format integrity/resource qualification conditional. |
| R29 · Focused utilities | Retain | Keep justified [Cargo inputs](../DEPENDENCIES.md#cargo-graph). Replace a dependency only when equivalent supported behavior and an actual benefit are demonstrated; lockfile count alone is not a target. |
| R30 · Canonical knowledge and support | Covered | [#1556](https://github.com/boburning/pinch64/pull/1556) already clarified help routes and documentation ownership. Keep [repository guides](../README.md), issues and Project canonical; no additional support-policy edit or knowledge service is needed. |
| R31 · Future surrounding systems | Covered | The [existing M6 owners](../IMPLEMENTATION_PLAN.md#m6--enhancement-and-hardware-expansion) already stage libretro-first achievements, maintained networking, capture/tooling and exact peripheral interfaces. Qualify one actual consumer before expanding a generic system. |

The conditional work uses existing package owners and normal independent review
and CI. It changes no current native default, guest semantics, PC-first delivery,
optional-feature gate, offline/account-free promise or **$0 upfront and recurring**
limit. Retaining a qualified integration is a completed disposition; it does not
create a replacement task.
