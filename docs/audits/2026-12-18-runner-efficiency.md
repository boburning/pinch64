# Runner efficiency follow-through, December 18, 2026

The December 18 investigation covered [06bd3a28](https://github.com/boburning/pinch64/tree/06bd3a282c45b74bcfc7aa5d299e46fecaab920c).
We checked its proposals against [85aa88d2](https://github.com/boburning/pinch64/tree/85aa88d27f91daf1ded4460ec579d1b97fa1c98a)
and live issues. The two changes are easier access to existing commands
and clearer evidence for deciding when specialist guidance helps.
There is no measured increase in completed work per allowance.

## Decisions and owners

| Work | Evidence and remaining gap | Disposition and next action |
| --- | --- | --- |
| Startup, instructions and context | [Start or resume](../DEVELOPMENT.md#start-or-resume) worked in a linked checkout with a separate build. The outer Cloud catalog lacked project entries. | Keep task-specific capability checks, [selective loading](../SKILLS.md#workflows-and-activation) and [native context controls](../DEVELOPMENT.md#context-and-effort). Record access failures and retry on changed access. Reject a global doctor or second state store. |
| Documents and source | Across four sections the prototype saved 466–1,174 bytes over heading discovery but added 177–185 bytes to known ranges. No task advantage was established. Two fresh solver searches truncated before narrower reads. | Keep the [implementation map](../README.md#find-an-implementation), Git and scoped `rg`. Defer a reader or structural search dependency (ast-grep or Tree-sitter) until repeated misses survive better links or require syntax-aware matching. |
| Tasks, relationships and claims | The [snapshot](../DEVELOPMENT.md#project-snapshot) started at 14:14 UTC. Direct Project queries after 18:55 and live threads supplied later status, dependencies and claims. [#52](https://github.com/boburning/pinch64/issues/52) and [#336](https://github.com/boburning/pinch64/issues/336) are closed. | Reuse selected API fields, paginated REST where needed and [explicit claims](../DEVELOPMENT.md#claim-and-hand-off-a-slice). Check writes on GitHub. Neither a board card nor a label grants a lock. Reject automatic allocation. |
| Dependencies, build and diagnostics | Locked offline Cargo build and dependency tree succeeded with cached downloads. [Triage](../DEPENDENCIES.md#triage-and-ownership) reached Renovate, direct alert access returned 403. | Keep lockfile and upstream checks, raw streams and Cargo JSON for machine consumers. Alert coverage remains unknown here. Defer a compiler wrapper until a consumer repeatedly loses diagnostics. |
| Test selection and execution | [#993 evidence](2026-12-13-engineering-efficiency.md#conservative-documentation-only-ci-selection) and [selector](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/ci/select_checks.py) distinguish known prose from unknown changes. No measured scheduling bottleneck here. | Use [focused checks](../TESTING.md#choose-the-smallest-useful-boundary) plus Required. Reject semantic skips. Revisit nextest for measured isolation or scheduling needs with doctest coverage preserved. |
| Execution, comparison and interruption | The task index exposed timing and handoff routes but lacked direct match-cache and walk recovery links. [Public controls below](#recovery-comparison) and [identity tests](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/conformance/nemu64-test/test_identity.py) exercise different restart boundaries. | Added [both routes](../README.md#build-and-verify). Keep [bench and player measures](../TESTING.md#measurement-and-control-evidence) separate from correctness reuse. No second runner or arithmetic layer. |
| Cartridge identity, TAS and compatibility | A generated image failed identification without a report. [Survey](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/bench/test_survey.py), [catalog](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/site/test_catalog.py) and [M64 controls](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/bench/test_m64.py) passed offline, including conflicting evidence. | Added direct [No-Intro and survey routes](../README.md#build-and-verify). Use existing [poll replay](../../tools/bench/README.md#test-gameplay-with-a-tas-recording) and [publication rules](../TESTING.md#compatibility-evidence-levels). No retail or gameplay qualification here. |
| CI failure evidence | [#1550](https://github.com/boburning/pinch64/pull/1550#issuecomment-7848276959) recovered two attempts through archives for reproduction preparation. PR head differed from checkout. A short excerpt lost `--features rdp,native-cpu`. Native matching also missed context. | Keep [attempt recovery](../DEVELOPMENT.md#inspect-a-failed-attempt). Reject the excerpt and any diagnosis claim. Revisit a read-only collector only for repeated residual errors with a demonstrated net benefit on fully expanded tasks. |
| PRs, review and merge facts | The [PR template](../../.github/PULL_REQUEST_TEMPLATE.md), selected live fields and [independent assessment](../DEVELOPMENT.md#independent-review) have distinct roles. Residual join costs are unknown. | Link one current evidence packet. Defer task or PR collectors until repeated reconstruction or missed joins justify maintenance. Reject generated approval, blanket effort cuts and universal eligibility verdicts. |
| Waiting, integration and cleanup | [#1328](https://github.com/boburning/pinch64/issues/1328) delivered the waiter. [#1550 integration](https://github.com/boburning/pinch64/pull/1550#issuecomment-7849057748) verified ancestry through a newer push. | Reuse [one owned wait](../DEVELOPMENT.md#wait-for-ci), guarded squash and [retirement checks](../DEVELOPMENT.md#verify-worktree-cleanup). No duplicate watcher or auto-merge. |
| Drift, handoff and release | Five mirrors matched. [Maintenance](../SKILLS.md#authoring-and-maintenance) and [release tests](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/package/test_release.py) passed, including missing assets. Handoff savings are unknown. | Keep [checkpoints](../DEVELOPMENT.md#recover-interruption) and [release metadata](../DEVELOPMENT.md#preview-releases) with their owners. Extend checks for concrete drift. Refine handoffs only after repeated reconstruction failures. Reject transcript storage and a second release planner. |
| Skills and hooks | [Four new file comparisons](https://github.com/boburning/pinch64/issues/641#issuecomment-7850319223) complement the [session result](https://github.com/boburning/pinch64/issues/641#issuecomment-7848275827). More assisted shell calls overall, with mixed completeness. | Updated the skill guide. [#641](https://github.com/boburning/pinch64/issues/641) retains native and field checks. [#1388](https://github.com/boburning/pinch64/issues/1388) retains native macOS verification. Linux advisory use stands and Windows activation stays disabled. |

Both open items were in [Verification](https://github.com/users/boburning/projects/3).
[#993](https://github.com/boburning/pinch64/issues/993) and #1328 were Done. No new milestone, release
condition or observation quota follows from these findings.

## Recovery comparison

The task was to finish both public comparisons after a partial batch failure,
reuse only valid matches and leave identical checkpoints. In Cloud Codex on
Debian 13 x86-64, Python 3.12.14, use [generated fixtures](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/bench/roms.py)
and two stable copies of the same default debug headless build (Rust 1.100.1).
Start each arm with a separate empty trusted cache. Run the
[documented sweep](../../tools/bench/README.md#resume-a-headless-comparison)
with `--fields 1 --timeout 45` and default reference execution.
Make `idle.z64` available initially and `tone.z64` only on retry.

| Retry after exit 1 | Sweep calls | Emulator launches | stdout + stderr bytes | Seconds |
| --- | ---: | ---: | ---: | ---: |
| Select just tone | 2 | 4 | 141 | 5.476 |
| Resubmit both | 2 | 4 | 163 | 5.813 |

Totals include the failed call. Both saved one match, then exited 0 with
the same two keys and contents. One run each, reversed retry order, shared
host caches uncontrolled. Timing includes process tracing for launch counts,
excludes setup and independent file checks. Resubmission avoids reconstructing
the missing list. It showed no speed or output advantage.

Reordering launched zero children. Replacing tone with compute at the same
path launched two. A damaged marker failed before launch. A fresh cache
recovered the affected case. [Sweep tests](https://github.com/boburning/pinch64/blob/b9ee4dff1c5ad963d82145a48764ead99ed5f8c6/tools/bench/test_sweep.py)
also cover interruption. Receipts carry no reusable timing or device proof.

## Limits on further tooling

Keep collection validity, observed result, omitted display and unresolved
interpretation separate. A future consumer needs source and tested revision,
run and attempt, complete invocation and configuration, every failure and
access to the full evidence. Stale, duplicate, contradictory or missing data
cannot pass. Check pagination, multiline context and adversarial text. Bound the full
display in bytes and link to omitted evidence. Treat raw inputs as data and keep sensitive
outputs private. Version structured output when a consumer needs it.

Stay with existing CLIs and standard-library owners. A task runner or Rust
migration needs demonstrated recipe complexity or shared Rust logic.
Reject a universal router, global rewrites, paid summarization and telemetry.
An isolated RTK filter trial would need repeated excess after native projection,
preserved exit semantics and evidence, and enough benefit to cover trust,
installation, tests and upkeep. Count expansions, failures, agents and review.
No attributable provider usage, cache or reasoning breakdown, plan delta,
tokenizer estimate or API cost comparison was available for this decision.
