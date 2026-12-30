# Engineering efficiency assessment — December 13, 2026

These measurements predate the [current CI selection](../DEVELOPMENT.md#check-selection)
and [wait procedure](../DEVELOPMENT.md#wait-for-ci). Use those for delivery.

## Outcome and scope

The strongest supported improvements are removing unrelated native CI work from
prose-only PRs, exposing information the benchmark already has when comparisons
fail, and making completed diagnostic work discoverable in its existing parent
issues. Preserve the current review, integration and guest-evidence standards.
The evidence does not justify a new coordinator, more runners, provider-specific
repository policy, or broad cuts to verification.

This is the dated assessment for [#993](https://github.com/boburning/pinch64/issues/993).
Initial source/policy was `2470f6dc17d46ab5e3a18d6c3b84f7eb73e69c40`.
[Implementation #995](https://github.com/boburning/pinch64/pull/995) owns the exact
candidate, independent High review, CI and integration record. This document
records evidence and dispositions; existing guides and issues remain the owners
of policy, priorities and acceptance. It creates no recurring reporting duty.

## Representative baseline

GitHub timestamps establish elapsed delivery and CI intervals, not time spent
thinking, implementing, reviewing or waiting in an agent session. Attributable AI
usage, account allowance consumption, agent idle time, total owner involvement,
and causal diagnosis-to-repair times were unavailable. No savings in those units
are claimed. Accepted engineering outcomes below matter more than PR counts.

### Delivery and CI sample

- The 70 most recently updated closed PRs retrieved at approximately 20:20 EST
  contained 69 merges and one declined experiment. Median PR-open-to-merge time
  was 12.47 minutes. This success-heavy convenience sample does not estimate all
  development lead time; implementation before opening a PR is absent.
- The fixed workflow creation window, December 13 **13:00–20:20 EST**
  (`2026-12-13T18:00Z`–`2026-12-14T01:20Z`), contained 303 workflow runs, of which
  150 were CI. Four REST result pages covered the complete window. At retrieval:

| CI event | Successful | Canceled | Failed | In progress |
| --- | ---: | ---: | ---: | ---: |
| Pull request | 63 | 27 | 2 | 2 |
| Main push | 21 | 35 | 0 | 0 |

Ten recent successful `Required` jobs, six PR and four main, took **521–762
seconds**, median **724.5 seconds**. The exact sample is runs
49185561874, 49185492990, 49183149828, 49187062346, 49187232214,
49187653067, 49185640834, 49189112992, 49187936242 and 49189145536.
Use the repository's [Actions history](https://github.com/boburning/pinch64/actions/workflows/ci.yml)
and REST `/actions/runs/{id}/jobs` for job and step timestamps; logs distinguish
compilation from test execution.

| Step in the ten-job sample | Median seconds |
| --- | ---: |
| Workspace tests | 197.5 |
| Libretro renderer tests | 79 |
| Host renderer/native tests | 72.5 |
| Qt Rust adapter tests | 58 |
| First RDP test pass | 49 |
| Workspace lint | 46 |
| Desktop renderer tests | 45 |
| Native package installation | 39.5 |
| Dependency cache restoration | 19 |

In 18 inspected jobs, job creation to start was 2–3 seconds, median 3; workflow
creation to job start was 3–18 seconds, median 4. This sample does **not** show
runner queue contention. Four inspected cancellations consumed 17 and 60 seconds
on main and 119 and 268 seconds on PRs. Superseded runs are not failed
integrations, and multiplying every cancellation by a full successful run would
overstate its cost. A canceled run supplies no verification for its commit.

[Run 49189145536](https://github.com/boburning/pinch64/actions/runs/49189145536)
restored an 841 MB cache hit and completed in 744 seconds. Its workspace test
step spent 104 seconds compiling within 206 seconds; Qt spent 58.30 seconds
compiling and 2.58 executing within 61 seconds. Libretro spent 10.36 seconds
compiling, 70.63 on cartridge tests and 7.81 on Vulkan tests. Both compilation
and execution matter. Dependency acquisition is not the dominant demonstrated
cost; these logs do not isolate linking sufficiently to select another linker.

### Outcomes, repairs and useful refusals

| Evidence | Engineering outcome and efficiency lesson |
| --- | --- |
| [M0 acceptance](https://github.com/boburning/pinch64/issues/20#issuecomment-7495287463) | Portable diagnostic completion, independent comparisons, restore and a deliberate wrong expectation were accepted with provenance and integrated CI. A scoped outcome can complete without waiting for unrelated host work. |
| [M1 replay acceptance](https://github.com/boburning/pinch64/issues/25#issuecomment-7504768990) | Cross-adapter state/scanout/PCM and restore evidence were accepted with explicit frontend, frame-freshness and emulated-ARM limits. The final record corrected an earlier canceled-main claim. Preserve this separation of implementation, integration and acceptance. |
| [#983 review repair](https://github.com/boburning/pinch64/pull/983#issuecomment-7683425049) | Independent review led to a reproduced REGIMM alias timing repair and focused reassessment. Review had observable defect-finding value. |
| [#941 packaging repair](https://github.com/boburning/pinch64/pull/941#issuecomment-7679014569) | A real archive-layout error and a test command producing no individual results were repaired; final Windows qualification required named QtTest pass records and an installed launch. Process exit alone was insufficient. |
| [#963](https://github.com/boburning/pinch64/pull/963) | An RSP representation change carried independent arithmetic/state review, differential controls and matched rendered PC observations. This delivered more than a microbenchmark result; sustained player scope remains separate. |
| [#990](https://github.com/boburning/pinch64/pull/990) | Cache timing was grounded in pinned console observations, with unmatched dense-writeback behavior left visible. Small verified slices remain useful when hardware uncertainty differs. |
| [#987 rejection](https://github.com/boburning/pinch64/pull/987#issuecomment-7683970229) | A plausible fetch-copy optimization passed correctness checks but showed no reliable benefit and material downside. Preserving the rejection avoids another speculative implementation cycle. |

Two PR failures in the fixed CI window caught
[RSP field-boundary](https://github.com/boburning/pinch64/actions/runs/49174922506)
and [idle-loop/stepping](https://github.com/boburning/pinch64/actions/runs/49172837598)
disagreements. The logs establish the failed assertions, not independently
whether code or expectations required repair. An older
[integrated-main failure](https://github.com/boburning/pinch64/actions/runs/48366847475)
had five libretro test initializers missing a new `replay` field. Shared-interface
ownership and full integrated verification address this actual interaction.
The distinct [APT 403 failure](https://github.com/boburning/pinch64/actions/runs/49125667065)
occurred before compilation; it is infrastructure evidence, not an emulator defect.

## Implemented improvements and evaluation

### Conservative documentation-only CI selection

[#937](https://github.com/boburning/pinch64/actions/runs/49147514377) and
[#974](https://github.com/boburning/pinch64/actions/runs/49176788362) changed only
allowlisted prose but spent 507 and 668 seconds in `Required`. Their native-step
sums were 465 and 623 seconds; retained historical step sums were 39 and 43.
Those sums are counterfactuals, not measured after results. Only **2 of the 69
sampled merges** qualify under the deliberately narrow allowlist. Do not apply
the per-eligible-PR saving to the entire repository.

The [selector](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/ci/select_checks.py) uses the complete raw,
NUL-delimited diff of a two-parent tested PR merge. Only regular-file additions
or edits under `docs/` ending in `.md`, or root `README.md`, `CONTRIBUTING.md`
and `SECURITY.md`, may omit native package setup and Rust lint/build/test steps.
Code, workflows, skills, fixtures, `docs/compatibility.json`, dependencies,
submodules, unknown paths, deletes, renames and nonregular files stay full.
Unavailable/empty/malformed selection and unexpected checkout shape stay full.

`Required`, whitespace, all Python tool checks, workflow lint, Rust formatting
and dependency/advisory policy remain. All main, scheduled and manual runs stay
full. No new service, action dependency, cache, permission or runner is added.
The [owning policy](../DEVELOPMENT.md#ci-and-merge-contract) requires removing a
document from eligibility if a future build or fixture consumes it.

Nine focused selector tests use real Git histories and merges. They cover an
earlier source change followed by prose, merge-parent scope, unknown/mixed
inputs, failure/malformed/missing-parent paths, modes and rename/delete handling.
The implementation PR itself must select full verification. Adoption fails if
a real mixed-input change opts out, an unconditional gate disappears, or main's
integration scope changes.

**Hosted after measurement:** the substantive audit-document [PR #998](https://github.com/boburning/pinch64/pull/998)
passed [run 49193594403](https://github.com/boburning/pinch64/actions/runs/49193594403)
on head `9ad8b481a8138d9946e4d166377db3e5796ff44a`. `Required` job
151334257356 ran from 01:43:39 to 01:44:19 UTC on December 14: **40 seconds**.
The selector logged `native=false`; all 17 conditional native steps were skipped,
while every retained check succeeded, including the five Python suites, workflow
lint, Rust formatting and dependency/advisory policy. Cache restoration took
20 seconds. The implementation's mixed workflow/tooling PR correctly selected
full verification and [passed in 635 seconds](https://github.com/boburning/pinch64/actions/runs/49192122625).

The observed selected run was 467–628 seconds (92.1–94.0%) shorter than the two
historical full documentation jobs. Different commits, hosts and cache states
make this an observational comparison, not a controlled paired speed estimate.
The actual selected run establishes correct gating and an observed duration;
it does not establish repository-wide throughput, AI-usage or owner-time savings.
All main runs retain full native integration; #995 and #998 record their exact
reviewed heads, guarded merges and integrated verification.

### Benchmark failure localization

The [existing comparator](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/bench/bench.py) already held both reports
but exited with only `cartridge report differs from BUILD`. It now preserves
the same canonical JSON equality and nonzero failure, adding one deterministic
JSON Pointer with bounded escaped baseline/current previews. Sorted object keys
and array indices determine diagnostic order. This is a reported observation
location, not a first-instruction or earliest-guest-time diagnosis.

| Same authored report inputs | Before | After |
| --- | --- | --- |
| Report-producing process invocations | 2 | 2 |
| Exit status | 1 | 1 |
| Differing observation identified | No | `/fields/1/audio/sha256` |
| Compared values shown | No | Baseline `"2222"`, current `"3333"` |

Eight standard-library tests cover equal reports, ignored metadata, missing
versus null, scalar types and signed zero, shape changes, optional-observation
refusal, pointer escaping and bounded output. Canonical comparison remains the
gate, successful output and artifact checks remain unchanged, and the decoded
baseline is created only after failure. This experiment establishes a removed
manual diagnosis step, not measured real-world repair-time or AI-usage savings.
The output format reuses [RFC 6901](https://www.rfc-editor.org/rfc/rfc6901).

### Reconcile existing work ownership

At retrieval, #454 had 93 comments containing 47,786 characters, #38 had 34 /
32,426, and #10 had 313 / 264,195. These are text sizes, not token or elapsed-time
measurements. #454's Current work still centered its December 9 roadmap even
though independent public handoffs, production SDL control and bounded outcomes
had subsequently landed. #38's initial generated-comparison pilot was already
complete in [#938](https://github.com/boburning/pinch64/issues/38#issuecomment-7678340859).

Updated the existing Current work sections in [#454](https://github.com/boburning/pinch64/issues/454),
[#38](https://github.com/boburning/pinch64/issues/38) and [#10](https://github.com/boburning/pinch64/issues/10)
with covered outcomes, active claims, remaining acceptance and the next useful
slice. All original acceptance text, historical evidence, labels and issue
states were preserved; fresh body comparisons and readback protected concurrent
work. Live source refreshes and independent review reconciled two newly completed
performance claims; the final #10 summary records those deliveries and directs readers
to subsequent handoffs. #454's pre-#577 destination finding is now historical,
with its regression obligation retained. This applies the existing handoff
policy; it adds no dashboard or ongoing reporting rule.

## Coordination, models and context

Keep the existing machine/execution, graphics and host/product workstreams, but
choose a concrete accepted outcome and one integration owner for each shared
boundary. Let capable idle agents take an independent ready slice or review.
Do not assign a model permanently to a subsystem or allocate work simply to keep
every runner busy. [M0's interface handoff](https://github.com/boburning/pinch64/issues/20#issuecomment-7493534886)
and the later libretro integration failure show why both independent work and
explicit shared-file ownership matter.

Current policy already permits coherent batching, focused local checks,
concurrent review/CI, reviewer continuation for repairs and evidence reuse across
unrelated base advances. No new rule is needed. Batch related operations when
they already share acceptance, independent expectations and rollback; do not
enlarge a risky guest-semantic change to meet a PR-size target. The observed
12.47-minute PR interval does not identify how much batching would save.

Keep the owner's accepted non-strict-base merge policy. The earlier
[#492 trial](https://github.com/boburning/pinch64/pull/492) introduced repeated
update-and-rerun races; the current contract records its reversal. This audit
found no evidence justifying another mandatory up-to-date cycle or persistent
coordinator. Exact-head merges, target-interaction review and successful full
main evidence remain the protection against independent changes combining badly.

Official provider documentation supports native context/effort/usage controls;
it does not establish optimal Pinch64 routing or available allowance here:

| Source | Application and limit |
| --- | --- |
| [Codex commands](https://learn.chatgpt.com/docs/cli/slash-commands) | `/status` reports session configuration/usage; supported `/usage` reports account activity. Concurrent account totals cannot be assigned to one PR without attribution. |
| [Claude usage](https://code.claude.com/docs/en/costs) | Session API estimates, subscription use, main-conversation cache data and local recent attribution have different scopes. Attribution shares can overlap and are not savings estimates. |
| [OpenAI caching](https://developers.openai.com/api/docs/guides/prompt-caching), [Claude caching](https://code.claude.com/docs/en/prompt-caching) | Stable prefixes and related session continuity can help. Model changes can rebuild caches; effort behavior varies by model/client. Do not trade correctness or fresh independent review for cache reuse. API mechanisms do not prove native subscription savings. |
| [Codex subagents](https://learn.chatgpt.com/docs/agent-configuration/subagents), [Claude subagents](https://code.claude.com/docs/en/sub-agents) | Use supported native settings and narrow packets. Fresh uninvolved review and selective parallel investigation provide value; additional workers also add requests and context. |

Local help identified Codex CLI `0.172.0-alpha.2`; no Claude CLI was present.
Help availability is not working provider access. [#641](https://github.com/boburning/pinch64/issues/641)
already records native discovery blockers and per-workflow qualification. Known
initialization failures were not retried without changed evidence.

The [skill evaluation](../audits/2026-12-11-agent-skills.md) found fewer calls in
grouped tasks: 51 to 38 and 31 to 20, with similar elapsed times. A refined
runtime task used 17 calls but took 317.3 seconds versus the baseline's 258.0.
There is no attributable token/cost measurement or isolated contribution for
every skill. Retain the small library provisionally, complete #641 in capable
runners, and narrow/remove entries that fail to earn their reading cost. Do not
add generic skills, universal low effort, or a usage dashboard from these data.

## Resources and tooling dispositions

| Proposal | Disposition and evidence required to reconsider |
| --- | --- |
| Existing Cargo dependency cache | Retain: verified hits, modest restoration cost, main-only writes and isolated checkout outputs. Do not share mutable Cargo/CMake output trees. |
| [sccache](https://github.com/mozilla/sccache/blob/main/docs/Rust.md) | Defer: linker invocations are excluded and incremental behavior needs care. Require measured net benefit including cache overhead and artifact-identity controls on actual Pinch64 builds. |
| [nextest](https://nexte.st/docs/design/why-process-per-test/) | Defer: cross-binary scheduling may help, but process isolation and Vulkan/SDL shared resources need qualification; compilation remains substantial. Require identical selected coverage, no new resource failures and repeatable end-to-end benefit. |
| Alternative linker or sharding | Defer: current step timings do not attribute enough linking cost; sharding repeats setup and complicates the Required aggregate. Obtain focused Cargo timing evidence first. |
| Reduced test debug information | Bounded experiment attempted, unavailable: locked offline core test compilation stopped before compiling because the download cache lacked `chacha20 0.10.2`. No profile changed. Cargo's [debug information controls](https://doc.rust-lang.org/cargo/reference/profiles.html) are separate from assertions/overflow; retain those checks and useful line diagnostics in any later matched trial. |
| More capacity, paid runners, new services | Reject now: no queue bottleneck or authorized spending premise. Existing hosted and local capacity cover distinct evidence needs. |
| Generic replay/reducer/fuzzer or orchestration system | Defer until a concrete failure cannot be handled by existing production commands/reports. The narrow comparator improvement consumes observations already collected. |
| Second initial native-comparison pilot | Reject as duplicate: #938 delivered it. Further work needs a distinct supported family or failure. |
| Universal checkpoints or recurring all-device/game matrices | Reject: qualified cold-start replay is already useful. Restore, physical-device and release claims retain their existing scoped evidence. |
| Fixed model routing, broad effort cuts, quota-consumption targets | Reject without same-task outcome/usage evidence. High-consequence review and uncertain hardware reasoning retain their depth. Useful accepted work, not allowance exhaustion, is the objective. |

Cloud Linux can perform public case execution, source-backed reduction, supported
native x86 execution, software Vulkan, offscreen SDL and applicable Qt lifecycle
tests. Hosted Windows can cover MSVC, filesystem and installed-package behavior.
The owner's PC remains valuable for actual Windows 11/physical GPU/driver,
paced audio/input and declared retail-performance claims. A software rendering
or compile result does not supply those observations. Reuse the existing
[Windows benchmark lease](../../tools/bench/README.md#coordinate-a-shared-windows-benchmark-host)
for attributable timing; no additional scheduler is warranted.

[QEMU replay](https://www.qemu.org/docs/master/devel/replay.html) reinforces
recording external nondeterminism at defined execution boundaries.
[LLVM bugpoint](https://releases.llvm.org/22.1.0/docs/CommandGuide/bugpoint.html)
demonstrates reduction against a preserved failure predicate. These transfer as
principles; their clock models, formats and infrastructure are not N64 evidence
or a reason to build parallel Pinch64 systems.

## Highest-value remaining outcomes

| Priority and owner | Next outcome and constraint |
| --- | --- |
| Current product path: [#10](https://github.com/boburning/pinch64/issues/10), [#11](https://github.com/boburning/pinch64/issues/11), [#370](https://github.com/boburning/pinch64/issues/370) | Finish or reject the currently claimed bottleneck experiments using matched whole-session observations, then qualify affected paced-player behavior. A native microbenchmark gain does not establish full-speed gameplay or audio continuity. |
| Shared correctness: [#26](https://github.com/boburning/pinch64/issues/26), [#29](https://github.com/boburning/pinch64/issues/29), [#38](https://github.com/boburning/pinch64/issues/38) | Continue independently grounded timing/device cohorts and carry useful failures across execution paths. Existing conformance agreement has limited actual generated coverage and two #391 blockers. Preserve scope rather than repeating broad walks as an abstract productivity target. |
| Reusable evidence: [#38](https://github.com/boburning/pinch64/issues/38), [#454](https://github.com/boburning/pinch64/issues/454) | Complete the existing conformance report-identity requirement and reuse the delivered public cold-start/control handoffs. Same-binary walk resume is documented but not enforced; a future identity repair must address source/patch/options and legacy skip files explicitly. No wrong-binary incident was established here. |
| Durable and packaged product: [#31](https://github.com/boburning/pinch64/issues/31), [#36](https://github.com/boburning/pinch64/issues/36), [#39](https://github.com/boburning/pinch64/issues/39), [#41](https://github.com/boburning/pinch64/issues/41) | Reuse ordinary save/cold-reopen scenarios at the delivered frontend and packaged boundary. Keep gameplay, restore, ordinary durability and physical output as distinct acceptance claims. |
| Skills: [#641](https://github.com/boburning/pinch64/issues/641) | Qualify native discovery and individual incremental value in already-authorized capable runtimes; record actual usage only when observable and attributable. |

These priorities preserve the Windows/Linux beta and unified
emulation/analysis/recompilation/native ambition. Optional M6 research remains
available when its dependencies and consumer are ready; it does not replace
the currently missing gameplay, performance, recovery and product evidence.

## Acceleration follow-through

The later December 13 investigation reuses this assessment and #993's delivered
improvements. Existing package acceptance and claims remain the tracking owners.
The plan already permits useful M3/M4/M5 work and bounded M6 experiments before
whole-milestone completion; another sequencing system would add no demonstrated value.

The [#971 rendered Windows comparison](https://github.com/boburning/pinch64/issues/10#issuecomment-7684836210)
reported SM64 32.0 to 36.3, MK64 42.3 to 45.4 and OoT 43.4 to 50.2 fields/s with
matching reports. The author disclosed host contention, and the measurements do
not establish sustained full-speed gameplay. The [real Qt worker comparison](https://github.com/boburning/pinch64/issues/11#issuecomment-7685191407)
after #999 retained identical 925-field output and media while reducing active
work from 18.57/18.64 to 17.14/16.28 seconds. Every run still had short audio pulls;
the software-rendered, dummy-audio environment did not qualify native presentation
or listening quality. These results favor continued CPU/RSP and integrated-player
work, followed by current attribution, over universal 2×/4×/8× targets.

| Next outcome | Existing ownership and decision |
| --- | --- |
| Sustained correct commercial play | #26/#29/#32/#10/#11/#39: keep current CPU timing, RSP execution and player owners working from the existing cohort. Pair an accepted optimization with matching guest observations and affected paced-player behavior; select a new bottleneck from current measurements. |
| Reproducible progress and reliable qualification | #38/#454: bind conformance skips to actual inputs before reusing them. The [production memory-objective slice #1008](https://github.com/boburning/pinch64/pull/1008) consumes existing scripted sessions and the authored SRAM counter to stop on known progress and demonstrate a cold diagnostic chain. Keep ordinary player durability and private-game qualification separate. |
| Useful advanced execution | #3/#2/#5/#6/#7/#4: preserve the [active strategy and execution-measurement claim](https://github.com/boburning/pinch64/issues/3#issuecomment-7685689339). E18 can proceed to full-machine receive-window applicability and total cost now: [#792](https://github.com/boburning/pinch64/issues/4#issuecomment-7662867680) already demonstrated two authored callers, generated callbacks and ordinary continuation. Compare the fastest qualified ordinary path, including existing idle skips, before adopting substitution. |
| Complete player journeys | #31/#36/#370/#41: advance clean launch, input, ordinary save, cold return and installed-package evidence concurrently with correctness and performance. The diagnostic save export in #1008 does not close ordinary-save or release acceptance. |

Retain larger compiled-region work where current eligibility and guard-cost
evidence justify it. Defer adoption of persistent machine code, another compiler
backend or a general service API without a demonstrated consumer and total-cost
advantage. Keep whole-game native execution/export as staged objectives; the
authored service probe does not establish whole-game automation. These decisions
need neither a new board nor a fixed allocation by provider. Capable cloud runners
can implement and qualify the public slices while existing local owners collect
private gameplay and physical-device evidence. No new paid capacity, recurring
service, review shortcut, dashboard or AI-usage savings claim follows from these data.
