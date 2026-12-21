# Agent skill research and evaluation — December 11, 2026

> **Archive note.** The QML skill has since retired from both catalogs.
> [Source details and license](../SKILLS.md#third-party-provenance)
> remain available for reproducing the evaluation.

**Frontend tooling direction superseded — December 18, 2026.** Future Qt
profiling, testing and build-tool adoption below is no longer a product work
queue. The retained QML skill serves baseline inspection and retirement;
new standalone tooling follows [Slint's actual consumers](../SLINT_MIGRATION.md#future-roadmap-work)
under #641/#370. Preserve the original evaluations, upstream provenance and
license records below; this change adds no new skill or tooling requirement.

Owner: [#641](https://github.com/boburning/pinch64/issues/641).
Initial source and accepted policy: `3d5509f14f04b75c6e5b94b172faa007afbc00d4`.
This record separates research, instruction evaluation, filesystem portability
and native provider qualification. [SKILLS.md](../SKILLS.md) owns operational use.

## Decision basis

The repository already supplies independent-expectation rules, bounded cases,
execution/restore contracts, public benchmark tools, a desktop control endpoint,
Qt lint/native tests and autonomous delivery policy. Another generic workflow
framework would duplicate those owners. The candidate workflows therefore route
specific investigations into existing evidence and commands. No entire external
collection, skill installer, MCP server, hosted evaluator or paid service is adopted.

The official guidance was read before implementation:

| Source | Applied lesson |
| --- | --- |
| [OpenAI latest-model](https://developers.openai.com/api/docs/guides/latest-model) | Remove redundant generic prompting through same-task evaluation; retain application-specific constraints. The mutable page showed GPT-6.3 during research; that does not change project model choices. |
| [Rethinking skills and prompts](https://developers.openai.com/blog/rethinking-skills-and-prompts-for-gpt-6-astra) | Narrow activation and selective references; complex recipes must earn their context and maintenance cost. |
| [Skill evaluations](https://developers.openai.com/blog/eval-skills) | Declare success first; capture actual runs; separate outcomes, activation and efficiency. Use simple deterministic checks where possible. |
| [Codex skills](https://learn.chatgpt.com/docs/build-skills) | Native `.agents/skills` discovery, explicit invocation and progressive disclosure. Optional UI metadata is unnecessary here. |
| [Claude skills](https://code.claude.com/docs/en/skills) | Native `.claude/skills` discovery; test fresh with/without runs and non-activation. Avoid provider-only hooks, dynamic commands and tool permissions. |
| [Agent Skills specification](https://agentskills.io/specification) | Matching names, concise descriptions, plain SKILL.md and on-demand supporting material. Format validity alone does not prove effectiveness. |

The available OpenAI skill creator initialized the candidates and its
`quick_validate.py` passed their final two-field frontmatter. Its personal-skill
installation workflow was inapplicable to the owner's explicit repository scope.
The repository checker uses Python's standard library and a deliberately narrow
valid YAML subset; it is not a replacement implementation of the full standard.

## External candidates

Pins below identify reviewed snapshots, not automatic update subscriptions.
Maintenance dates are upstream UTC commit dates. Entry sizes are repository
bytes, not measured model tokens. Reference-only material is not redistributed.

| Collection and pin | Individual candidates and recurring task | Disposition, costs and compatibility |
| --- | --- | --- |
| [Qt](https://github.com/TheQtCompanyRnD/agent-skills/tree/6b14b705c2cda548cf7d40d0473320ffea5bb642), December 1; BSD-3-Clause option | `qt-qml`, native QML changes; 14,244-byte entry | Selectively adapt to concrete interaction defects. Instruction-only; moderate task-specific activation. Corrections and retained license below. |
| Same Qt pin | `qt-qml-review` (10,175 bytes), `qt-cpp-review` (14,278), native reviews | Reference only. Useful binding/QObject/thread/model checks, but mandatory custom linters, treating lint as authoritative, and fixed line-count subagent splits conflict with existing review. QML linter alone is 69,770 bytes. |
| Same Qt pin | `qt-qml-profiler` (24,624), QML/scene-graph latency | Defer active adoption. Requires debug-enabled application, qmlprofiler and a bundled XML parser. QML cost is distinct from guest RDP/VI work. Reconsider on an actual trace-analysis task. |
| Same Qt pin | `qt-qml-test` (16,727), `qt-qml-test-run` (17,623) | Selective reference/defer. Async TestCase/SignalSpy patterns help; blanket assertion bans, one-test-file-per-source rules, scaffolding and routine approval gates do not fit existing native qualification. No bundled runner/parser adopted. |
| Same Qt pin | `qt-ui-design` (25,612), `qt-cmake-project` (10,165) | Reference only. Use relevant input/accessibility and modern CMake facilities. Existing brand, working module/lint targets and build ownership do not need migration or mandatory MCP-first research. |
| Same Qt pin | Documentation generation, Canvas/Figma and Widgets-to-Quick skills | Defer. No current consumer justifies more triggers, generated documentation or external design-service dependencies. |
| [Apollo](https://github.com/apollographql/skills/tree/02e1fc572a830921a7109d34b566289d05117389), December 3; MIT | `skills/rust-best-practices`, Rust work; 4,405-byte entry, 103,288 bytes with chapters | Reference only. Broad all-Rust activation and blanket unwrap, all-features, assertion-count and abstraction rules add little beyond current Rust tooling and emulator contracts. No runtime dependency, but potentially frequent context loading. |
| [Android](https://github.com/android/skills/tree/3b5552aefa4cdf0fe5996a002ff4dea7f0e14fe9), December 8; Apache-2.0 | ANR audit (1,757), profiler (3,204), JNI security (30,481), AGP/testing specialists | ANR/profiler deferred to actual Android work; JNI is selective reference for the current Rust boundary. adb/device/Perfetto permissions and the bundled trace-processor launcher need their own reviewed setup. Android tooling is not a PC skill prerequisite. |
| [RenderDoc](https://github.com/rudybear/renderdoc-skill/tree/de33576fa0a4ee739b4b0434d10d710880d604c6), February 28; MIT | `.claude/skills/renderdoc-gpu-debug`, frame inspection; 15,817-byte entry | Defer direct adoption. Depends on separately installed rdc-cli, native/Python libraries, local Windows paths and installation fallbacks. Broad renderer triggers do not establish N64 coherence. Use existing Vulkan/RenderDoc documentation first. |
| [Superpowers](https://github.com/obra/superpowers/tree/522986dabe61efd8bee711a6ffe30df679cf6195), December 12 UTC; MIT | `using-superpowers`, brainstorming, systematic debugging | Reject framework adoption. Global workflow routing, aggressive activation and owner design approval conflict with autonomous project policy. Debugging ideas are reference-only; no hooks or scripts imported. |
| [Matt Pocock](https://github.com/mattpocock/skills/tree/26fa27ad68141638ee4bc87a99b37dbca79a13da), December 11; MIT | `engineering/diagnosing-bugs` (8,664), code review (6,706), to-tickets, grilling | Debugging is reference-only. Reject active review/ticket/grilling workflows: fixed subagent counts, tracker setup, hypothesis quotas and repeated human decisions duplicate or displace current ownership. |
| [Impeccable](https://github.com/pbakaus/impeccable/tree/b1f13fb119aae2a19c84545bc2f57d71c6cd2a20), December 12 UTC; Apache-2.0 with third-party notices | Native/interface design; 7,268-byte entry | Reference design principles; defer upstream tooling. Current skill subtree is 62 files / 2,214,575 bytes with executable engine launch/download logic, browser helpers and provider integrations. It is not merely a small design checklist, nor a Qt correctness workflow. |
| [STE80 Humanizer](https://github.com/Dodaios/ste80-humanizer/tree/dc94757522792c4af70371a81a01465a6079ec28), November 24; MIT | Technical prose edits; 14,970-byte entry plus references/linter | Reject active installation. Broad documentation triggers and rigid two-pass style rules do not establish factual reconciliation. Existing writing/contracts suffice; no optional linter adopted. |

### Official collections and additional resources

- [openai/skills at 49f948f](https://github.com/openai/skills/tree/49f948faa9258a0c61caceaf225e179651397431)
  explicitly declares the collection deprecated. Its Apache-2.0 creator is a
  historical reference, not a maintained collection to install wholesale.
  The current [openai/plugins examples at 31d70cc](https://github.com/openai/plugins/tree/31d70cc1dabdeb08f4e12e9b2209de4d262e7f96)
  are distribution references; no inspected example supplies N64-specific semantics.
- [Anthropic skill-creator at c82f95b](https://github.com/anthropics/skills/tree/c82f95bc9d46711013adb11f692bcd915f559ce0/skills/skill-creator)
  is Apache-2.0. The reviewed
  [official plugin at c976f69](https://github.com/anthropics/claude-plugins-official/tree/c976f697a0dd0ea98e9836908c6954f490674239/plugins/skill-creator)
  has matching creator/script tree objects. Fresh baseline/blind comparison
  methods are useful; its full iterative human-feedback/description-optimization
  workflow is not a project prerequisite. Its evaluator invokes `claude -p` and
  writes temporary command files; it was inspected, not executed or installed.
- [Agent Skills reference validator at 83021e2](https://github.com/agentskills/agentskills/tree/83021e2be457a9b6679148719c1f6074f0ad975e/skills-ref)
  is Apache-2.0, Python 3.11+, Click/StrictYAML. Optional fuller validation can
  help when the library adopts more standard features. It is not a new required
  network-fetched dependency for this two-field instruction profile.
- [ytakano/rust_skills at 9692ab7](https://github.com/ytakano/rust_skills/tree/9692ab77d916cb5aeb7f190651b76861c8a876f0)
  has a relevant trace/state-machine conformance concept, but no license was found
  in its inspected tree. Do not vendor. Its C++-to-Rust port framework also exceeds
  this task's needs.
- [Trail of Bits at c8b8821](https://github.com/trailofbits/skills/tree/c8b882174a4a67ef0ff56ea9eb1f02fd62e764e5)
  provides property-based-testing and DWARF research ideas. Keep reference-only
  or defer to a concrete debug-info task; inspect CC-BY-SA-4.0 reuse obligations
  before adaptation. Generic modern-C++ prescriptions do not supersede Qt ownership.
- Prefer the [Khronos Vulkan Guide](https://docs.vulkan.org/guide/latest/synchronization.html),
  [Cranelift/Wasmtime fuzzing guidance](https://docs.wasmtime.dev/contributing-fuzzing.html),
  [Rust compiler guide](https://rustc-dev-guide.rust-lang.org/) and
  [Miri](https://github.com/rust-lang/miri) as primary references for the relevant
  low-level task. No maintained official emulator-specific skill was established
  by this search. Existing Pinch64 hardware research remains the expectation source.

### Qt adaptation and trust review

The complete selected QML entry was read before adaptation. The exact source
and retained license fingerprints are in [provenance.json](../../tools/skills/evals/retired-qml/provenance.json).
BSD-3-Clause terms are preserved, with original Pinch64 contributions under the
repository's GPL-3.0-or-later grant. MIT/Apache candidates remain references;
their collection licenses do not authorize unrelated linked binaries/assets.

Three upstream assertions contradicted primary Qt documentation:

| Upstream claim | Verified distinction |
| --- | --- |
| readonly properties are evaluated once | A readonly property may contain a [reactive binding](https://doc.qt.io/qt-6/qtqml-syntax-objectattributes.html#read-only-properties). |
| clipping forces an offscreen subtree pass | The default renderer documents [scissor/stencil clipping](https://doc.qt.io/qt-6/qtquick-visualcanvas-scenegraph-renderer.html#clipping). |
| ordinary subtree opacity always uses a temporary surface | [Item opacity and layer opacity](https://doc.qt.io/qt-6/qml-qtquick-item.html#layer-opacity-vs-item-opacity) have different composition behavior. |

The adaptation keeps binding/notification, focus, lifecycle and delegate reasoning,
uses the configured native tools, and removes broad style mandates, forced review
sharding, silent reporting and routine permission requests. No rejected executable
was run or installed. Rejected scripts were inspected only far enough to establish
their surface and disposition; this is not a full security audit of those tools.

## Portable infrastructure

The simplest common native directory was investigated and not established.
[Codex configuration](https://learn.chatgpt.com/docs/config-file/config-reference)
describes `skills.config` as enable/disable rules, including absolute paths, not
an additional relative search root. Claude documents `.claude/skills`, not native
`.agents/skills` discovery. Both providers support skill-directory symlinks, but
[Git core.symlinks](https://git-scm.com/docs/git-config#Documentation/git-config.txt-coresymlinks)
can materialize those links as text.

An isolated, locally committed fixture measured these outcomes:

| Layout / checkout | Claude path readable | Same bytes | Clean checkout |
| --- | --- | --- | --- |
| Directory symlink, `core.symlinks=true` | yes | yes | yes |
| Directory symlink, `core.symlinks=false` | no | no | yes |
| Generated ordinary files, true | yes | yes | yes |
| Generated ordinary files, false | yes | yes | yes |
| Generated ordinary files, linked detached worktree | yes | yes | yes |

This supports generated ordinary mirrors with one canonical owner and a small
offline drift check. It does not establish native Windows execution. There is no
runtime bootstrap/synchronization, hook, global installation or network service.
The checker refuses links, unexpected components, dynamic shell injection and
provider permission metadata, checks local reference files and retained license
hashes, and fails on missing/drifted mirrors. Its writer does not delete unknown
files. Existing Python CI capacity is sufficient.

The actual library at `46605e68a61532cbae47420611eb936136d818a2` was then tested
in two fresh full repository clones and one linked detached worktree. The ordinary
clone and the `core.symlinks=false` / `core.autocrlf=true` clone both exposed all
five identical skill bodies. Checks from a nested crate directory passed;
`--write` refreshed zero files; all three checkouts remained clean. This tests
the delivered mechanism beyond the small research fixture. It remains Linux
filesystem evidence, not native Windows or provider discovery.

## Evaluation design and results

Acceptance criteria were recorded on #641 and in the evaluation inputs before
writing the skill bodies. Seven tasks cover CPU diagnosis, hardware-derived
regression design, performance evidence, renderer recovery, QML review, executable
public-case qualification and an ordinary spelling change. Both arms receive
the same prompts and immutable baseline source. Expected answers/rubrics and
other agents' outputs are withheld from solvers. Authored performance/renderer/QML
scenarios are labeled as such and are not alleged defects or measured runs in
the current emulator.

The instruction condition receives only the catalog and reads matching skills
on demand. This exercises catalog selection in a fresh generic agent; it is not
native provider activation evidence. Static tasks are assessment/design. Runtime
tasks use the same unchanged Linux x86-64 executable, built with the pinned Rust
1.100.1 toolchain and locked dependencies, without GPU/UI/native-CPU features.

The [committed prompts, criteria, results and replay instructions](../../tools/skills/evals/README.md)
retain the evidence. Fresh generic subagents inherited the GPT-6 Astra Pro model
identity; the exact API model identifier and effective effort were not reported.
No solver delegated. The initial evaluated skill snapshot is
[`46605e6`](https://github.com/boburning/pinch64/tree/46605e68a61532cbae47420611eb936136d818a2/.agents/skills).

| Task group | Baseline tool calls / seconds | Assisted tool calls / seconds | Interpretation |
| --- | --- | --- | --- |
| Hardware, performance, renderer, QML, ordinary edit | 51 / 372.9 | 38 / 355.0 | Fewer calls with similar core conclusions. Baseline reread three truncated responses; assisted runs had four guessed-path misses and one unavailable PDF. |
| CPU mismatch and public diagnostic qualification | 31 / 258.0 | 20 / 252.1 | Fewer calls, similar elapsed time, but diagnostic invocations increased from five to seven. Both had one unnecessary compiler PATH probe failure. |
| Same runtime tasks after session refinement | Same original baseline | 17 / 317.3 | Four diagnostic invocations; overlapping negative-control evidence reused and no custom handoff wrapper required. Slower elapsed time; one corrected orchestration syntax error. |

Counts above exclude orchestration wrappers and coordination messages and are
solver-reported. They are group observations, not controlled causal savings or
per-skill measurements. Concurrent scheduling and tool latency confound elapsed
time; token usage and cost are unavailable. One small, nonrandom sample cannot
establish statistical confidence, general accuracy or latency improvement.

Both arms independently reached the important conclusions:

- The CPU mismatch is intentional: the program produces `0x37`; the control
  expects `0x38`. Completion comparison metadata does not locate a bad instruction.
- LW/LWU extension literals and unretired, non-writing delay-slot SD fault
  expectations respect the M0 loader's limits. These were test designs, not new
  hardware measurements or executed mutation tests. The assisted answer also
  consulted the primary MIPS manual directly.
- Identical executables, zero native work, unequal tracing and ordered sampling
  do not establish the proposed speedup or presented FPS.
- Cross-generation images cannot localize the black window; failed restore must
  preserve dirty live progress and report its outcome truthfully.
- The QML assignment removes the availability binding. Both answers correctly
  scoped the possible zero-size clipping. The assisted answer explicitly covered
  readonly reactivity and post-completion native focus; the latter was absent
  from the baseline's verification design. This was one completeness difference,
  not a newly detected core defect.
- M0 passed 26/26 comparisons and M1 passed 32/32; the negative control performed
  all 26 comparisons and failed exactly one. The reference backend, completion
  and unavailable-comparison fields were checked. The delivery agent separately
  replayed the inspected assisted handoff and reproduced the same results.
- The ordinary spelling edit loaded no specialist and triggered no unnecessary
  emulator verification in either arm.

A third fresh QML solver used the reviewed, unmodified Qt skill. It also reached
the correct answer after checking primary documentation and correcting upstream
inaccuracies. The adaptation therefore has no demonstrated accuracy advantage
on that case. Its entry is 3,399 bytes versus 14,244 upstream, a 76.1% reduction
in instruction bytes, not measured token savings. Its single-case wall time is
not comparable with the five-task groups.

The original assisted runtime performed redundant qualification and wrote a
custom replay wrapper. The session workflow was refined to reuse valid evidence
for overlapping tasks, repeat the affected failure, and prefer existing replay
commands. A separate fresh runtime comparison records that refinement without
discarding the first result. It preserved the same correct diagnosis and complete
positive/negative observations, with four executable invocations and five case
executions. It had no unexpected command failures, but one packaging call failed
before executing a tool due to JavaScript syntax. Fewer calls and repeated case
executions therefore did not translate into a measured elapsed-time improvement.

### Retention decision

Retain four first-party workflows and one selective Qt adaptation as a bounded
initial library. The group-level reduction in calls, explicit evidence routing
and small QML completeness improvement justify this limited trial. They do not
prove that all five entries independently contribute. Keep per-workflow utility
and native provider acceptance open on #641, and narrow/remove entries that
repeatedly add reading without a useful outcome.

| Workflow | Scope retained | Scope combined or deferred |
| --- | --- | --- |
| Divergence | Bounded wrong-observation diagnosis and precise continuation | Unified execution and generalized game fixes share this boundary; no future compiler prerequisite. |
| Conformance | Independent hardware expectation derivation and discriminating fixtures | No generic all-Rust test skill. |
| Performance | Artifact identity, equivalent guest work and measured cost attribution | Existing benchmark/profile tools remain authoritative; no new profiler installation. |
| Session | Available public cases, guest/host observations and safe recovery | Graphics, input, saves and gameplay qualification share ownership checks; unavailable GPU/device paths remain unqualified. |
| QML | Concrete bindings, focus, lifecycle and native bridge interactions | Qt review/profiling/testing/design/build material stays selective reference or deferred. |

Architecture/prior-art evaluation, technology/dependency decisions, work selection,
delivery, documentation reconciliation and platform release gates already have
owners in the repository. No separate skills were created for them. All five
activation descriptions total 1,410 characters; bodies are loaded selectively.
No always-on framework, fixed subagent quota or repeated human approval was added.

## Provider qualification and remaining work

The available CLI reports `codex-cli 0.172.0-alpha.2`; no Claude CLI is available.
Codex generated its local protocol schema, including `skills/list`, successfully.
The following no-model discovery attempts failed before initialization:

1. Ordinary app-server: could not open `/home/agent/.codex/state_5.sqlite`.
2. Documented per-process `sqlite_home` in scratch: read-only filesystem error.
3. Also redirected `log_dir` to scratch: the same read-only error.
4. Native `codex exec --ephemeral` with those supported local output settings:
   failed to initialize the in-process app-server with the same error.

No global config, auth, permissions or project trust were changed. File readability
and generic-agent skill use do not prove native Codex/Claude invocation. A writable,
authorized Codex runtime and a capable Claude session would unlock discovery,
explicit invocation and positive/negative implicit-activation checks. Exercise
Windows and relevant cloud checkouts as separately scoped observations.

Keep #641 open for these provider acceptance gaps. Existing #2/#26/#32 retain
execution qualification, #10/#40 retain performance, #30/#9 graphics, #36 progress,
#370 the native frontend and #454 agent session control. This initiative adds no
new device or future-platform dependency to their PC work. Revisit deferred skills
only against a concrete recurring task and a fresh comparison.
