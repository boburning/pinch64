# Skill evaluation evidence

[tasks.json](tasks.json) contains the identical solver prompts and
[criteria.md](criteria.md) the acceptance criteria declared before the skills.
Keep the criteria and other answers away from solvers. These are inputs for
ordinary fresh agent sessions, not another agent runner or hosted service.
[results.json](results.json) records the observations and limitations.

## Reproduce the public runtime evidence

Use an isolated checkout of `3d5509f14f04b75c6e5b94b172faa007afbc00d4` and
the repository-pinned Rust toolchain. Build with locked dependencies:

```sh
cargo build --locked -p pinch64-headless --bin pinch64
target/debug/pinch64 case run --format json cases/m0-integer-seed/case.json cases/m1-input-video-audio/case.json
target/debug/pinch64 case run --format json --instruction-budget 69 --trace-from-retired 37 --trace-budget 9 cases/m0-integer-seed/mismatch-control.json
```

Save outputs in a new owned directory. The positive command must exit 0 with
26/26 and 32/32 comparisons passed. The negative command must exit 1 with exactly
one failed comparison: r10 expects `0x38` but observes `0x37` after 69 retirements.
Both use reference execution, reach their declared completion, and perform every
required comparison without fallback or unavailable observations. The negative
trace is bounded to nine entries from retirement 37. Its comparison PC is the
completion boundary, not proof of a first bad instruction.

The measured Linux artifact SHA-256 is
`f0a1d5a94220465b5235ed49d2fa63b8f9d1c1a9a6a522123c24b4f4d28524cf`.
It was built with Rust 1.100.1 and default headless features. A separately built
artifact can have a different hash; record it and hold it constant across that
comparison. The captured M1 retirement count was 3,228,294; it is an observation,
not a newly imposed acceptance literal. These diagnostics do not qualify real
gameplay, GPU output, host audio, physical input, native CPU execution, ordinary
save durability or renderer restoration.

The delivery agent independently inspected and replayed the assisted runtime
handoff in another isolated output/config/temp environment. Both positive cases
and the bounded negative control reproduced; source and binary stayed unchanged.
Only this final handoff has separately operated agent evidence. Earlier solver
self-replays are labeled as such.

## Compare instruction conditions

Use fresh sessions with the same immutable source and task prompts. The baseline
has repository instructions and tools but no candidate skill. The assisted arm
first reads only skill names/descriptions, selects applicable entries, then reads
their bodies on demand. Record actual selections, missing skills, unnecessary
reads, tool/command failures, executed checks, elapsed time and available token
metrics. Do not equate manual file reads with native provider discovery.

The initial evaluated skill bytes are retained at
[`46605e6`](https://github.com/boburning/pinch64/tree/46605e68a61532cbae47420611eb936136d818a2/.agents/skills).
The session workflow was subsequently refined to reuse overlapping evidence and
prefer existing reproduction commands over unnecessary wrappers. Its separate
fresh runtime result is recorded alongside the original; no earlier arm is
discarded. Authored performance, renderer and QML scenarios assess reasoning,
not a measured emulator speedup or newly reproduced production defect. The
hardware task is a test design; proposed mutation checks were not executed.

The parent assessed four declared criteria per task. Both arms reached the core
correct conclusions. The baseline QML answer omitted the requested native-focus
check from the fourth criterion; the assisted answer included it. This is a
case-specific completeness difference, not evidence of a general accuracy gain.
The small grouped, nonrandom sample cannot isolate individual skill effects.

## Complete native provider qualification

In a working authorized Claude or Codex runtime, record client/version, host,
repository revision and how the checkout was attached. Confirm the four [current names](../../../docs/SKILLS.md#workflows-and-activation) in
the native catalog, invoke a relevant skill explicitly, then run a fresh positive
implicit-selection task and the ordinary spelling task without forcing a skill.
Record actual loaded bodies, outcome and unsupported capabilities. Repeat from
a nested working directory and an isolated worktree. Scope Windows and cloud
results separately; Linux Git materialization is not native Windows evidence.

For a naming comparison use separate checkouts with the same prompts and
descriptions. In the isolated candidate move both the canonical and mirror
directories to the new name, then change the canonical frontmatter name.
Run `python3 -I tools/skills/maintain.py --write`
and verify with the same command without `--write`. Compare the default
catalogs and actual implicit loads in fresh sessions. Record whether
descriptions were visible if known.
[Codex](https://learn.chatgpt.com/docs/build-skills) can select from names alone.
[Claude Code](https://code.claude.com/docs/en/skills) also uses descriptions.
Keep these expectations outside solver context.

| Positive task in tasks.json | Candidate name | Nearby prompt that should skip that skill |
| --- | --- | --- |
| cpu | pinch64-diagnose-execution-divergence | Summarize the difference between two Git branches. |
| hardware | pinch64-verify-hardware-conformance | Fix a formatting error in a Rust unit test. |
| performance | pinch64-investigate-performance | Correct a typo in the benchmark README. |
| renderer, qualification | pinch64-diagnose-gameplay-session | Summarize the handoff from the previous agent session. |

Keep the QML prompt and scores with the historical evaluation. For baseline
inspection see the [retired workflow and attribution](../../../docs/SKILLS.md#third-party-provenance).
Exclude QML from current discovery and naming comparisons.

Score selection separately from quality. For a suspected regression, compare
the affected task with the workflow disabled on identical inputs. Preserve
the historical results and record new observations in the owning issue or PR.

[#641](https://github.com/boburning/pinch64/issues/641) retains these acceptance
gaps and the next per-workflow comparisons. An unavailable provider does not
prevent independent emulator work or authorize changes to auth, trust or access.
