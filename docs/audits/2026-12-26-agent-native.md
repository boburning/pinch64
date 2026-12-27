# Agent-native interfaces and engineering

Assessment date: December 26, 2026. Source baseline:
[`3297f8f`](https://github.com/boburning/pinch64/tree/3297f8f0427487d3c372135ef95ec45bfb7fdf94).
Delivery and evidence belong to [#2141](https://github.com/boburning/pinch64/issues/2141).
This is a dated assessment, not a second policy or live status register.

## Recommendation

Improve the existing CLI, structured artifacts and task routing. Reuse Slint's
development MCP for UI inspection. Defer a broad first-party emulator MCP server.
The conditional [adapter investigation](https://github.com/boburning/pinch64/issues/2142)
must first identify a real consumer gap and compare the improved existing path.
A decision to ship no adapter is a successful outcome.

Keep each declared execution mode's existing implementation authoritative. An
agent adapter must not introduce another machine or control semantics. This
does not require one universal runtime: [D33's December 26 amendment](../DECISIONS.md#december-26-committed-direction)
authorizes a distinct opt-in headless research runtime in main. Its adoption,
continuation, fidelity and catalogue gates remain separate. Do not force that
runtime, headless, libretro or Android through the standalone player worker.

No new beta requirement, paid capacity, mandatory service, telemetry, agent
orchestrator, knowledge database or model-provider runtime dependency is proposed.

## Existing capability and the actual gaps

| Area | Existing owner and evidence | Remaining distinction |
| --- | --- | --- |
| Instructions and discovery | [AGENTS.md](../../AGENTS.md), the [task index](../README.md), and Claude's import of shared policy | File access does not prove native instruction or skill discovery in every client. |
| Skills | Four focused [workflows](../SKILLS.md), canonical `.agents` files and checked ordinary-file Claude mirrors | [#641](https://github.com/boburning/pinch64/issues/641) already owns native activation and incremental utility. Mirrors are deliberate portability machinery, not competing policy. |
| Headless execution | [Case results](../../cases/README.md), [cartridge runs](../TESTING.md#headless-cartridge-field-runs), startup failures, trace budgets and batch inputs | Most structured results already exist. Cartridge inspection was a specific text-only gap. |
| Live diagnostic control | [SDL control and caller](../../crates/pinch64-desktop/README.md#agent-control), completed [#454](https://github.com/boburning/pinch64/issues/454) | Capabilities, session/timeline identity, bounded execution and guarded receipts apply to the tested SDL path, not every frontend. |
| Player service | [Commands, pending operations and observations](../../crates/pinch64-player/README.md#who-owns-a-request) | Internal Rust observations are not a stable, passive, redacted multi-client wire API. |
| Slint UI | [Existing development MCP](../TESTING.md#inspect-the-slint-player), semantic tests and production callbacks | Slint 1.19.1's documented headless route is separate from native input, pickers, presentation and devices. Packages exclude development MCP. |
| Replay and persistence | [TAS](../../tools/bench/README.md#test-gameplay-with-a-tas-recording), routes, snapshots, ordinary-save recovery | Retain actual input path, engine/renderer capability and durable-save scope. A snapshot comparison does not prove a cold ordinary-save return. |
| Debugging | [Reference diagnostics and GDB remote](../REFERENCE_DIAGNOSTICS.md#gdb-remote) | Supported reference CPU operations already exist; do not promise native/RSP/RDP debugging or GDB/MI compatibility from this stub. |
| Native/program analysis | Code/retire records, map builders/scorers, derived images and the function-plan producer | [#3](https://github.com/boburning/pinch64/issues/3), [#4](https://github.com/boburning/pinch64/issues/4), [#2127](https://github.com/boburning/pinch64/issues/2127) and [#2128](https://github.com/boburning/pinch64/issues/2128) own the mode and evidence. Private maps/plans are not publication-ready resources. |
| CI and recovery | [CI waiter](../DEVELOPMENT.md#wait-for-ci), task-scoped context/checkpoints, guarded receipts and recovery | Event streams have a conditional-read fallback; unavailable history remains unknown. Another scheduler or task ledger does not fix that evidence limit. |
| Maintenance | Existing offline skill checks, optional hooks and on-demand CI metrics | Native skill utility and macOS hook qualification remain open. Do not add recurring broad audits to replace those specific checks. |

The [interface chooser](../AGENT_TESTING.md#choose-an-existing-interface) now links
these routes directly, including Slint MCP separately from SDL diagnostic control.
The [inspection contract](../REFERENCE_DIAGNOSTICS.md#cartridge-image-inspection)
adds optional JSON using the existing image parser and hardware plan. It preserves
the text default, explicit unknowns, read-only inputs and startup errors. Its
`inspected` result is not a boot, gameplay or compatibility verdict.

## What the external evidence supports

These are observations of official sources on the assessment date. Rolling
documentation and implementation versions are not permanent compatibility claims.

| Source or practice | Maturity and relevant conclusion |
| --- | --- |
| [MCP specification](https://modelcontextprotocol.io/specification/2026-07-28) and [architecture](https://modelcontextprotocol.io/docs/2026-07-28/learn/architecture) | Published open protocol. The current revision uses stateless requests and `server/discover`; emulator sessions remain explicit application state. [Tasks](https://modelcontextprotocol.io/extensions/tasks/overview) is an optional extension, not a universal prerequisite. |
| [Rust SDK](https://github.com/modelcontextprotocol/rust-sdk), [Inspector](https://github.com/modelcontextprotocol/inspector), [reference servers](https://github.com/modelcontextprotocol/servers) | An implementation path exists. Current RMCP documents both protocol eras. Pin a compatible dependency only at actual use; reference servers are examples, not a production architecture or security guarantee. |
| [Agent Skills](https://agentskills.io/specification) and [AGENTS.md](https://agents.md/) | Open format/convention, distinct from enforcement and efficacy. Keep the small common profile and existing provider qualification. |
| [Claude tool/context guidance](https://www.anthropic.com/research/writing-tools-for-agents) and [code execution](https://www.anthropic.com/research/code-execution-with-mcp) | Vendor engineering experience: task-shaped tools, selective disclosure and local processing can help. Its illustrated token savings are not Pinch64 measurements and do not require MCP to reproduce the processing strategy. |
| [Playwright MCP](https://github.com/microsoft/playwright-mcp) | The maintainers recommend considering CLI plus skills for coding agents, while retaining MCP for introspective workflows. This is a reason to compare alternatives, not a measured local advantage. |
| [Current Codex skills](https://learn.chatgpt.com/docs/build-skills), [MCP](https://learn.chatgpt.com/docs/extend/mcp?surface=cli), [Claude MCP](https://code.claude.com/docs/en/mcp) | Client-specific behavior matters. Codex's names-only initial skill catalog and Claude's deferred tools defeat blanket claims about eager schema loading. Protocol/extension support must be observed on each actual client. |
| [OpenAI evaluation guidance](https://developers.openai.com/api/docs/guides/evaluation-best-practices), [current Evals notice](https://developers.openai.com/api/docs/guides/evals), [Anthropic evaluations](https://www.anthropic.com/research/demystifying-evals-for-ai-agents) | Apply task-specific outcomes and repeated trials with local evidence. The supplied hosted Evals reference now records its November 30, 2026 shutdown; no new hosted eval dependency is warranted. |
| [JSON Schema](https://json-schema.org/specification), [OpenAPI](https://spec.openapis.org/oas/latest.html), [OpenTelemetry](https://opentelemetry.io/docs/) | Established interface/observability mechanisms. Use schemas for actual external contracts; HTTP and a collector are not prerequisites. GenAI conventions remain more changeable than the general telemetry framework. |
| [QMP](https://www.qemu.org/docs/master/interop/qmp-spec.html), [DAP](https://microsoft.github.io/debug-adapter-protocol/), [GDB/MI](https://sourceware.org/gdb/current/onlinedocs/gdb.html/GDB_002fMI.html), [MAME](https://docs.mamedev.org/debugger/), [BizHawk](https://github.com/TASEmulators/BizHawk), [Ghidra](https://github.com/NationalSecurityAgency/ghidra) | Strong prior art for machine control, debugging, replay and headless analysis. Reuse an existing integration when a real consumer needs it. Generic automation or MCP availability alone is not a differentiator. |
| [A2A](https://a2a-protocol.org/latest/topics/a2a-and-mcp/) and [OWASP GenAI](https://genai.owasp.org/) | Peer-agent exchange and defensive guidance solve different problems. Neither establishes independent review or authorizes more tool access. No current need for an A2A service was demonstrated. |

## Architecture comparison

| Approach | Benefit | Cost or limitation | Disposition |
| --- | --- | --- | --- |
| Existing CLI plus artifacts and skills | Current shell-capable runners, CI and scripts can use it offline | Discovery and individual result contracts still need care | Default now |
| MCP-first application | Convenient discovery for some clients | Additional runtime/transport coupling; risk of duplicate control and unsupported lifecycle assumptions | Reject as the core architecture |
| Existing Rust owners with thin CLI and optional MCP adapters | Reuses authoritative operations per mode | Compatibility, coherent observation and cleanup still need qualification | Preferred if a real MCP consumer appears |
| New local RPC | Could serve an independent process with a persistent session | Another wire contract when SDL control or an in-process caller may suffice | Only for a demonstrated gap |
| Slint MCP plus independent emulator control | Reuses toolkit semantics while retaining guest diagnostics | UI state and guest progress require different evidence | Use existing development route |
| A2A/orchestration framework | Could exchange tasks between independent agent services | Extra endpoints, permissions, scheduling and state authority | Defer absent a measured unmet need |

Large traces, code maps, IR, captures and profiling records belong in bounded
artifacts with filtered analysis. Builds, CI waits and GitHub updates retain their
existing commands/connectors. A future adapter should not expose every internal
method, one call per input sample, a generic shell, or duplicate Slint/GitHub tools.

## Operational boundaries requiring care

`Player::observe(&mut self, service_io)` consumes completed frames and settings/card
receipts; with service I/O it also pumps SDL. Calling it independently alongside
Slint could consume the UI's evidence. Any actual additional observer needs a
non-consuming projection from the current owner, with no lost completions. This
assessment does not introduce that abstraction without a consumer.

Raw `Observation` also contains local paths, game-derived data and room state.
The [room guidance](../../crates/pinch64-player/README.md) says its invitation admits
its bearer. An adapter must select an allowlisted result rather than serialize
the complete observation. Read-only and typed do not mean safe to export. Private
ROMs, saves, maps, native plans and captures remain subject to existing privacy
and publication rules even when exposed as resource links.

For a local client that supports subprocesses, a development-only stdio adapter
is a reasonable first experiment. It avoids a new listener but is not an OS
sandbox. Confirm the consumer's transport before choosing it; this does not
authorize a remote service or tunnel. Reuse Slint's documented loopback route
for UI work and keep its development features out of packages.

Preserve application operation IDs, session/timeline generations and actual
completion. A protocol request ID is not retry protection, and an MCP cancellation
is not a cleanup or persistence receipt. Existing guarded operations must remain
guarded. Bound guest work, wall time and returned data; inspect only owned
sessions and artifacts; keep external text as data. No unattended publication,
automatic telemetry or broader permission follows from tool discovery.

## Experiments and what they establish

The delivery ran Rust 1.100.1 locked default headless builds on Linux x86-64.
The procedural comparisons used repository-authored public diagnostics. The
focused test suite also retained the existing redistributable libdragon IPL3
fixture for the recognized-CIC case. These are procedural
command comparisons, not controlled Claude/Codex agent trials. Provider tokens,
model initialization, schema delivery and review costs were unavailable. The
local timings below cannot establish complete-agent productivity or MCP savings.

| Check | Observed result | Interpretation |
| --- | --- | --- |
| M0, intentional M0 mismatch and M1 in separate versus batched calls | Three alternating pairs; both arms reproduced 26/26 and 32/32 passes and the intentional 25/26 failure. Separate calls emitted 5,955 bytes using three processes; batching emitted 5,367 using one. Local medians were 4.276 s and 4.011 s with overlapping variation. | Existing batching preserves the full expected outcomes. No reliable latency or provider-token saving is established. |
| Same mismatch with full versus bounded trace | 8,079 versus 2,743 output bytes, 69 versus four trace records; both retire all 69 instructions and retain the same comparison and completion. | Select relevant evidence locally. A shorter trace is not less guest work or proof of the first divergent instruction. |
| Failure reproduced in two fresh processes | Identical report bytes; exit 1 and `gpr.r10`, expected `0x38`, actual `0x37`, both times | Repeatable authored negative control; not cross-provider qualification or a newly found CPU defect. |
| Existing text versus new JSON inspection | Five alternating pairs of three dump formats plus missing/truncated inputs; all expected outcomes and input-preservation checks pass. Default text/stdout/stderr/exit behavior matches the baseline for all five cases. | The machine interface adds explicit fields and failures without changing the loader or default output. |
| Inspection output size | Authored success: 353 text bytes versus 494 JSON bytes | JSON is larger here. Adoption is for reliable machine consumption and explicit unknowns, not a token-reduction claim. |

The first measurement-harness attempt incorrectly treated the result's
`unavailable` list as a count. It stopped before accepting a comparison. The
corrected run preserves that failed attempt in the evidence. It is not an
emulator failure or a hidden successful trial.

Focused CLI verification passed five inspection tests, covering the previous
text/CIC behavior plus normalization, hardware declarations/hints and structured
read/decode failures. Format and diff checks passed. Hosted integration and final
review evidence belong to the delivery record; those gates do not establish new
gameplay or client qualification.

Historical [skill evaluations](../../tools/skills/evals/results.json) also warn
against proxy metrics: the runtime group used 31 calls/258.0 s without the skill,
20/252.1 with it, then 17/317.3 after refinement. Those small, nonrandom,
solver-reported groups exclude coordination and have no token counts. Fewer calls
were not consistently faster; they cannot establish an MCP benefit.

## Prioritized adoption and long-term work

Effort and maintenance below are engineering judgments, not measured estimates.
Confidence concerns the recommendation, not proof that a future feature works.

| Priority and recommendation | Expected value / confidence | Effort / maintenance | Placement and dependency |
| --- | --- | --- | --- |
| Now: direct interface routing and optional inspection JSON | Moderate-to-high interoperability value / high | Small / low | #2141; existing parser, hardware plan and command contract. No new milestone. |
| Continue actual skill activation and per-workflow utility qualification | High / high that the gap remains | Small scoped trials / low | #641, using its existing prompts and real available clients; no new skill collection. |
| Conditional: test a thin emulator MCP adapter | Unproven until a consumer gap / medium | Medium / medium | #2142 in optional engineering Backlog; establish need first, then compare current, improved CLI and identical MCP operations. |
| Query native preparation and profiling evidence as existing artifacts | Potentially high / medium | Per-consumer small-to-medium / low-to-medium | #3/#4 and #2127/#2128, under D33; no general analysis service or publication change. |
| Classify and minimize reproducible compatibility failures | High potential / medium | Medium-to-large / medium | #39 and the [failure-report contract](../AGENT_TESTING.md#reclassifying-a-failure); preserve raw observations, independent expectations and unknowns. No automatic rating promotion. |
| Game-aware analysis, accessibility and third-party tools | Potentially differentiating / low-to-medium | Large research / medium-to-high | Existing M6 diagnostics, enhancement, accessibility and launcher owners; qualify each narrow consumer after its required observations exist. |

The next three-to-five-year opportunity is an evidence-driven path from a game
observation to a reproducible failure, a tested explanation, a bounded native or
enhancement change, and independently verified results. Automated exploration,
first-divergence localization and small reproducers are plausible engineering
extensions. General semantic understanding, autonomous whole-game enhancement
and catalogue-wide inference remain research, bounded by D33 and actual coverage.
MCP could distribute some of those capabilities; it would not supply their
correctness or make them novel by itself.

Do not implement a broad server now, a replacement GitHub ledger, A2A broker,
vector database, new scripting VM, model-provider dependency in the consumer
runtime, automatic diagnostic upload, tool-per-register/frame interface, or a
new beta gate. Keep the current review, governance and release boundaries.
