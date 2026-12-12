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
repository revision and how the checkout was attached. Confirm the five names in
the native catalog, invoke a relevant skill explicitly, then run a fresh positive
implicit-selection task and the ordinary spelling task without forcing a skill.
Record actual loaded bodies, outcome and unsupported capabilities. Repeat from
a nested working directory and an isolated worktree. Scope Windows and cloud
results separately; Linux Git materialization is not native Windows evidence.

[#641](https://github.com/boburning/pinch64/issues/641) retains these acceptance
gaps and the next per-workflow comparisons. An unavailable provider does not
prevent independent emulator work or authorize changes to auth, trust or access.
