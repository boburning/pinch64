# Audits and experiments

Use the [task index](../README.md) for current work and
[Decisions](../DECISIONS.md#register) for accepted direction. The records
below describe the revisions, proposals and evidence at the time.

## Native builds and execution

- [D33](../DECISIONS.md#d33-delivery-boundaries) and its
  [catalogue scope](../DECISIONS.md#december-27-catalogue-scope) govern the
  [native builds proposal](2026-12-22-native-builds-proposal.md).
  See the [reuse audit](2026-12-22-reuse-audit.md) and
  [draft integration and public trial](2026-12-26-native-runtime-inventory.md)
  for earlier work.
- [Phase A gates](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test),
  [current bring-up and cost clock](2026-12-26-bring-up-guide.md),
  [symptom index](2026-12-26-bring-up-guide.md#symptom-index) and
  [frame-rate methods](2026-12-24-frame-rate-methods.md).
- [Execution design](2026-12-23-execution-architecture.md) and the
  [current memory and execution contracts](../ARCHITECTURE.md#memory-code-and-execution).

## Architecture and roadmap

- [Rust ownership and contributor setup](2026-12-30-rust-first.md)
  records the caller inventory, provisioning comparison and verification.
- [ARM and Android assessment](2026-12-29-arm-android-strategy.md) records
  current physical evidence, ARMSX2 lessons and bounded follow-through under
  D33/D34, M4-05 and the existing constrained-host investigation.
- [December 9 roadmap](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-09-roadmap.md) identified a repeated skip in the
  conformance walker. [December 11 architecture and portability](2026-12-11-architecture.md)
  reproduced it, a hard-linked save overwrite and an incorrect PAL report.
  [Current runner evidence](../TESTING.md#nemu64-test-baseline) keeps
  historical baselines separate.
- [December 15 proposals](2026-12-15-roadmap.md) and
  [follow-through](../IMPLEMENTATION_PLAN.md#december-15-audit-follow-through).
- [Architecture proposal](2026-12-24-architecture-proposal.md) and
  [assessment](2026-12-24-architecture-assessment.md). Its
  [Gherkin snapshot](../spec/README.md) may differ from current behavior.

## Desktop player

- [Earlier frontend comparison](2026-12-13-frontend-reassessment.md) and
  [raw measurements](2026-12-13-frontend-results.json).
- [Slint behavior inventory](2026-12-19-slint-player.md) and the
  [cutover matrix](../SLINT_MIGRATION.md#6-final-acceptance-matrix).

## Development and agent workflows

- [Engineering and CI costs](2026-12-13-engineering-efficiency.md) and
  [build versus adopt](2026-12-18-build-versus-adopt.md). The [December 18 retry comparison](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-18-runner-efficiency.md#recovery-comparison)
  reused the same matches with four launches in either arm. Resubmission
  saved list reconstruction. One run per arm showed no speed advantage.
- [Source-of-truth audit](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-24-source-of-truth.md) found wrong execution, quality
  and release guidance despite 2,286 valid links. See [#1966](https://github.com/boburning/pinch64/issues/1966)
  for corrections and [work selection](../WORK_SELECTION.md) for priority.
- [Agent skills](2026-12-11-agent-skills.md) and
  [agent tools and MCP](2026-12-26-agent-native.md).
  [#2142](https://github.com/boburning/pinch64/issues/2142) tracks the
  conditional adapter investigation.
- [Agent autonomy, decision authority and experimental development](2026-12-29-agent-autonomy.md)
  reads the stopped execution research and drafted the standing authority to
  explore that the owner approved, with a landing rule added the next day, as
  [D35](../DECISIONS.md#d35-delivery-boundaries).
  [Who decides](../DEVELOPMENT.md#who-decides) and the
  [research rules](../WORK_SELECTION.md#research-and-effectiveness) hold what
  was adopted.
- [Engineering agility](2026-12-30-engineering-agility.md) measures delivery,
  local feedback, guide accuracy and the noise of timed runs on a cloud host.
  It found speed research limited by evidence, and led to the workspace test
  profile and the link check for the guides. The owner then adopted the
  [`Caused-by:` line](../DEVELOPMENT.md#specify-the-change) for repairs as a
  standing practice and removed
  [D35](../DECISIONS.md#d35-delivery-boundaries)'s limit on the number of open
  explorations.
