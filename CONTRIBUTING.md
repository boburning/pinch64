# Contributing to Pinch64

Pinch64 is a Rust N64 emulator under active development, with standalone desktop,
Android, headless, and first-class libretro interfaces over one machine core.
Project #3 and the issues record what is implemented and what remains.

## Choose and deliver work

Use [Issues](https://github.com/boburning/pinch64/issues) and
[Project #3](https://github.com/users/boburning/projects/3) for priorities,
dependencies, and current status. Check for an existing work package before
creating another. Keep cohesive hardware/capability work together rather than
opening a PR for each game. An issue should state its outcome, stable work-package
ID, scope, dependencies, acceptance criteria, and evidence needed for closure.

1. Read [AGENTS.md](AGENTS.md), the issue, and relevant
   [documentation](docs/README.md). Choose Ready work whose prerequisites are met.
2. Work on an owned branch/worktree and mark the issue In progress. Keep changes
   within the shared core and host contracts. Update durable documentation with
   changed behavior.
3. Open a linked PR explaining the problem, resulting behavior, checks actually
   run, and remaining limits. Use `Refs #…` while required acceptance remains open.
4. Obtain consequential independent review. For substantive agent-authored or
   materially modified changes, use a fresh, non-writing subagent with explicitly
   requested native **high reasoning effort**, under the
   [review contract](docs/DEVELOPMENT.md#independent-review). Repair confirmed
   defects and reassess affected changes.
5. Merge through the protected PR route after applicable `Required` checks and
   review pass. Keep the reviewed head steady; use the exact head constraint.
   Refresh for conflicts or relevant interactions, not unrelated base advances.
6. Keep applicable acceptance gaps visible and close an issue only when its
   stated scope is satisfied. Under the [current host scope](docs/TESTING.md#current-host-verification-scope),
   additional product-device qualification is deferred without gating PC delivery.
   Applicable local/cloud execution evidence supports routine work, including the
   required staged [M0 cloud demonstration](docs/DEVELOPMENT.md#m0-proof-from-a-fresh-cloud-checkout).
   Mixed-host issues may retain pending device qualification while downstream PC
   work uses their completed relevant behavior. Confirm the remote merge and complete owned-resource
   cleanup under the [runner lifecycle](docs/DEVELOPMENT.md#continuous-runner-lifecycle).

The workflow is **Backlog → Ready → In progress → Review → Verification → Done**.
Merge readiness, feature completion, and release qualification are separate.
Repository documents retain durable contracts and dated evidence; GitHub owns
live status. Do not maintain a competing Markdown backlog.

## Build and test

[Setup and checks](docs/DEVELOPMENT.md#bootstrap-and-build-inputs) lists the
pinned toolchain, native prerequisites, and commands. The `Required` check runs
the formatting, lint, build, test, and dependency-policy checks on every PR; a
green check is merge evidence, not emulator validation.

Follow the [testing strategy](docs/TESTING.md). Add the smallest meaningful check
for a real behavior or failure risk. Preserve independent expected results and
strict safety assertions while avoiding incidental coupling, redundant suites,
arbitrary coverage targets, or exhaustive platform/game matrices. Compiler output
does not prove native code executed, and emulator agreement alone does not prove
hardware behavior. Report the boundary of each result.

Before adding dependencies or reusable infrastructure, inspect the existing
owner's supported API and follow [dependency policy](docs/DEPENDENCIES.md). Use
locked inputs, preserve provenance, and explain concrete gaps for custom code.

## Files, privacy, costs, and license

Preserve original games and saves. Use first-party synthetic or appropriately
licensed fixtures. Never commit copyrighted ROMs/BIOS, personal saves, credentials,
private conversation archives, or unreviewed game-derived captures. Keep explicit
diagnostic exports separate from automatic collection. No automatic telemetry,
mandatory account/backend, paid runner, paid capacity, or new recurring service
is authorized.

Original Pinch64 code uses **GPL-3.0-or-later**. By contributing, you confirm the
right to provide your contribution under that license. Preserve third-party
licenses and provenance; see [LICENSE](LICENSE), [COPYING.md](COPYING.md), and the
dependency policy. Project licensing does not replace review of the revisions and
files actually incorporated or the requirements of a release artifact.
