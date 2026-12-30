# Audits and experiments

Use the [task index](../README.md) for current work and
[Decisions](../DECISIONS.md#register) for accepted direction. The records
below describe the revisions, proposals and evidence at the time.

## Native builds and execution

- [D33](../DECISIONS.md#d33-delivery-boundaries) and its
  [catalogue scope](../DECISIONS.md#december-27-catalogue-scope) govern the
  [native builds proposal](2026-12-22-native-builds-proposal.md).
  See the [reuse audit](2026-12-22-reuse-audit.md) and
  [runtime inventory](2026-12-26-native-runtime-inventory.md) for earlier work.
- [Phase A gates](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test),
  [bring-up guide](2026-12-26-bring-up-guide.md),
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
- [December 9 roadmap](2026-12-09-roadmap.md) and
  [December 11 architecture and portability](2026-12-11-architecture.md)
  informed the [near-term plan](../IMPLEMENTATION_PLAN.md#near-term-evidence-and-parallel-work).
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

- [Engineering and CI costs](2026-12-13-engineering-efficiency.md),
  [runner workflows](2026-12-18-runner-efficiency.md) and
  [build versus adopt](2026-12-18-build-versus-adopt.md).
- [Agent skills](2026-12-11-agent-skills.md),
  [sources of truth](2026-12-24-source-of-truth.md) and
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
  profile and the link check for the guides.
