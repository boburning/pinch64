# Repository agent skills

The repository skills provide focused investigation workflows over existing
Pinch64 contracts and tools. They do not choose the backlog, change authorization,
replace independent review, or define another emulator API. [AGENTS.md](../AGENTS.md)
owns shared instructions; technical guides own contracts; Issues and Project #3
own work; a runner prompt owns the immediate objective.

## Workflows and activation

Use a workflow when its description matches a concrete task. Read only the
relevant linked sections. Ordinary changes need no specialist invocation.
The [initial evaluations](../tools/skills/evals/README.md) and
[follow-up comparisons](https://github.com/boburning/pinch64/issues/641#issuecomment-7850319223)
show mixed effects on tool calls. [#641](https://github.com/boburning/pinch64/issues/641)
tracks native invocation and the value of each workflow on real tasks.

| Skill | Use it for | Boundary |
| --- | --- | --- |
| [pinch64-divergence](../.agents/skills/pinch64-divergence/SKILL.md) | A reproducible wrong guest observation or execution/restore disagreement | Localize evidence before a generalized fix; covers unified execution boundaries without inventing future backends. |
| [pinch64-conformance](../.agents/skills/pinch64-conformance/SKILL.md) | An uncertain hardware expectation or a hardware-derived regression | Independent derivation and the existing test owner; not every Rust test. |
| [pinch64-performance](../.agents/skills/pinch64-performance/SKILL.md) | A measured slowdown or optimization adoption claim | Artifact identity, equivalent guest work and attributable costs; not a mandatory profiling pass. |
| [pinch64-session](../.agents/skills/pinch64-session/SKILL.md) | Public diagnostic qualification or graphics/input/progress recovery across guest and host | Exercise the affected adapter. Distinguish Slint semantic tests, installed player behavior and SDL diagnostics. |

Game compatibility, saved progress and graphics investigations use the relevant
boundary above. Architecture/prior-art evaluation, dependency selection,
work coordination/delivery, release qualification and documentation reconciliation
stay with their existing guides. Add a separate skill only after a recurring
task demonstrates a gap that these workflows and normal model judgment do not cover.

For the standalone player, use the [Slint interaction checks](TESTING.md#frontend-integration-qualification)
and [paced session comparisons](../tools/bench/README.md#compare-paced-sessions)
under #370. The [earlier QML evaluation](#third-party-provenance) is historical.

## Discovery and invocation

A personal skill can locate an optional host launcher and explain local
setup. Keep paths and SDK choices there. The repository workflows own
[what to verify](TESTING.md#verify-a-change-on-another-host) regardless of
which launcher is available. Use distinct names to avoid shadowing them.

Canonical source is `.agents/skills/<name>/`. Generated ordinary-file copies in
`.claude/skills/<name>/` expose the same bytes to Claude. Edit only canonical
files; the check below rejects drift. No runtime generator, global install,
network fetch, hook or personal memory is required. Both roots are versioned,
so isolated worktrees receive the version on their branch. Repository LF
attributes keep the source/license fingerprints stable across checkouts.

| Client | Native repository location | Explicit invocation |
| --- | --- | --- |
| Codex CLI/IDE | `.agents/skills`, discovered from the working directory toward the repository root | `$pinch64-performance` or select it with `/skills` |
| Claude Code | `.claude/skills/<name>/SKILL.md` | `/pinch64-performance` |
| Other Agent Skills clients | Use the client's supported repository mechanism | Verify actual loading in that client. |

If a specialized investigation has no native match, use the
[workflow table](#workflows-and-activation) only when discovery is unavailable
or flagged as incomplete. A missing entry alone can be intentional. Never
use a file read to bypass a disabled skill, a denial or a user-only setting.
Skip workflows already loaded. Follow only the matching link to
`.agents/skills/<name>/SKILL.md` in the active worktree and resolve its links
from the skill's directory. If nothing applies, continue with the
[task index](README.md).

See [OpenAI skill discovery](https://learn.chatgpt.com/docs/build-skills) and
[Claude skill discovery](https://code.claude.com/docs/en/skills).
Start a fresh session after adding a skill if the client caches its catalog.
Provider trust, permissions and supported version still apply. A cloud session
needs the repository attached/checked out; some older Claude project threads and
self-hosted environments have [documented exceptions](https://code.claude.com/docs/en/claude-projects#what-threads-pick-up-from-your-repositories).
A web chat with a GitHub connector alone does not prove repository skill discovery.

Symlinks were considered and tested. With `core.symlinks=false`, Git materializes
a directory link as a text file and the linked skill cannot be read. Generated
ordinary files avoid this prerequisite on Windows without a synchronization
service or independently maintained instructions. Native Windows and provider
invocation still require their own observations; see the evaluation record.

## Authoring and maintenance

Run the following from the checkout root with the pinned Rust toolchain.

```sh
cargo xtask skills --write
cargo xtask skills
cargo test --locked -p pinch64-repo skills::
```

With or without `--write`, the command also checks that every local link
and heading reference resolves in the root documents, `docs/*.md` and each
`tools/*/README.md` and `crates/*/README.md`. It reads inline links outside
fenced code, so put an example of a link in a fence. The error names the
link that failed. A link is read from the folder of its file, one segment
at a time. It cannot start with `/` or climb above the checkout root, even
to come back in. It does not check external addresses, other Markdown
files or the dated records under `docs/audits`, which describe an earlier
revision. Review covers those.

The `--write` option refreshes known generated files only after validating the
sources and mirror layout. It refuses unexpected components and never deletes
extra files. Inspect and remove a retired skill's generated files explicitly. Run the
check in a fresh checkout/worktree when changing discovery infrastructure.
`Required` checks content, local file references, provenance pin formats, the
retained license digest and exact mirror equality, plus the checker's failure
paths. It does not fetch or reverify the upstream source digest, invoke
a model or prove useful activation. The check validates this library's small
profile, not every feature of the Agent Skills specification.

Link directly to the owning section and to any named repository tool using
relative Markdown links. The offline check verifies files and plain Markdown
headings (including same-file fragments). It cannot verify command behavior.
Keep changing flags, capabilities and status in their owners. Describe how to
choose the tool and interpret the evidence.

Keep only standard `name` and `description` frontmatter, with a plain matching
name and a JSON-quoted single-line description (valid YAML). Describe the
specific task that triggers the skill early in the description. Keep the
body short.
For multiple paths, let the symptom or claim point to the relevant section.
Link to authoritative documentation for procedures. The current profile permits only
SKILL.md and a retained LICENSE.txt: adding executable resources, hooks, tool
permissions or dependencies needs a concrete benefit and normal review before
expanding it. Optional provider UI metadata is unnecessary for these workflows.

The implementation owner of a skill change owns its evaluation, provenance,
generated copies and delivery. Use existing dependency triage to inspect relevant
upstream changes; do not auto-update external instructions. Compare the pinned
source and license, review every adopted instruction/resource, recheck the
affected positive and negative tasks, and record the new disposition in the PR.
An upstream repository's reputation or license does not make its instructions
project authority. Apply [instruction trust](DEVELOPMENT.md#instruction-trust-and-policy-changes)
and [dependency adoption](DEPENDENCIES.md#agent-workflow).

## Third-party provenance

The [retired QML workflow](https://github.com/boburning/pinch64/blob/99d88dce01208e87186348cb3e2c3f48485e5635/.agents/skills/pinch64-qml/SKILL.md)
adapted selected ideas from [The Qt Company's qt-qml](https://github.com/TheQtCompanyRnD/agent-skills/blob/6b14b705c2cda548cf7d40d0473320ffea5bb642/skills/qt-qml/SKILL.md).
The [archived provenance](../tools/skills/evals/retired-qml/provenance.json)
records the upstream revision, digest and changes. Keep the
[complete BSD-3-Clause notice](../tools/skills/evals/retired-qml/LICENSE.txt)
with that record. No endorsement by The Qt Company is implied.

The [active provenance file](../tools/skills/provenance.json) now lists no
third-party adaptations in either catalog. Original Pinch64 text and tools follow
[COPYING.md](../COPYING.md).

## Evaluation and scope

The [research and evaluation record](audits/2026-12-11-agent-skills.md) documents
candidate dispositions, evidence and outstanding provider checks. Repeat
representative tasks in fresh sessions on identical source/input/binary artifacts,
with and without the candidate workflow. Keep expected answers away from solvers.
Include ordinary tasks that should not load a specialist. Retain a workflow for
material outcome or efficiency value, not merely instruction compliance.

Distinguish task results, native discovery, implicit activation and explicit
invocation. Record actual model/provider/version, host, commands and limits.
Report tokens and timing only when observed. A small exploratory sample has no
statistical confidence, and instruction size is not measured token savings.
Use the existing issue for unavailable environments rather than adding a hosted
evaluation platform or paid service.

Recheck affected examples when a real failure exposes misleading advice,
discovery behavior changes, or a new model or tool may make guidance redundant.
Capture recurring failures as small public regressions. Check that the name
alone identifies the task and the description distinguishes close alternatives.
Compare activation before renaming a skill. See the [provider probes](../tools/skills/evals/README.md#complete-native-provider-qualification).

Use the committed [task prompts, criteria and results](../tools/skills/evals/README.md)
for the next comparison. Review individual utility during normal use: narrow or
remove a workflow that repeatedly adds reading without improving evidence or
reducing work. The initial group result is not a permanent retention exemption.
