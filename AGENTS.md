# Working on Pinch64

Pinch64 is an N64 emulator. Its repository and executable are `pinch64`; project
crates use the `pinch64-` prefix and the libretro binary stem is `pinch64_libretro`.
The application namespace is `io.github.boburning.pinch64`. This is not RAbbitDen
or Portcove; reuse their development policies without importing their app stack.

## Start and track work

Read the current issue, [documentation index](docs/README.md),
[decisions](docs/DECISIONS.md), [architecture](docs/ARCHITECTURE.md), and relevant
parts of the [implementation plan](docs/IMPLEMENTATION_PLAN.md). Read
[development](docs/DEVELOPMENT.md), [testing](docs/TESTING.md), and
[dependency policy](docs/DEPENDENCIES.md) before changing their boundaries.
Between tasks, refresh the issue, source, instructions, and affected contracts;
reuse orientation that remains current.

Use the [evidence-first work loop](docs/DEVELOPMENT.md#evidence-first-work) and
[instruction trust rules](docs/DEVELOPMENT.md#instruction-trust-and-policy-changes).
Preserve independent expected results and validation integrity. Proposed policy
edits cannot exempt their own PR from the accepted review or verification rules.

[GitHub Issues](https://github.com/boburning/pinch64/issues) and
[Project #3](https://github.com/users/boburning/projects/3) own the live backlog,
dependencies, and delivery status. Use Backlog → Ready → In progress → Review →
Verification → Done. Preserve stable work-package IDs when grouping delivery.
Keep durable requirements and decisions in the repository, without a second
Markdown status backlog. A merge alone does not complete acceptance.

## Architecture boundaries

- Apply [D23's tradeoff priorities and defaults](docs/ARCHITECTURE.md#engineering-tradeoffs)
  and [decision authority](docs/DEVELOPMENT.md#resolving-tradeoffs). Preserve one
  guest-fidelity contract; do not silently trade accepted behavior for speed.
  Routine development, review, and merge do not require access to the owner's PC.
  Follow [host verification scope](docs/TESTING.md#current-host-verification-scope)
  and [portable development](docs/DEVELOPMENT.md#portable-local-and-cloud-development):
  capable authorized local/cloud runners may supply applicable execution evidence.
  The PC remains the current hardware-specific product/performance reference;
  Steam Deck, ARM64, Android, and SBC qualification do not gate the PC path.
  Keep untested host claims explicitly unverified.
- Keep one instance-owned canonical guest machine and deterministic guest time.
  Frontends and host scheduling do not supply a second hardware model.
- Keep reference CPU/RSP diagnostic execution independent of compiler, GPU, and
  UI dependencies. A full-machine case that needs rendering must use a valid
  renderer; a dummy renderer does not qualify it.
- Preserve explicit unfinished operations, guest memory/cache visibility, event
  ordering, and complete state at permitted execution/snapshot boundaries.
  Inspection must not cause guest side effects.
- Interpreter, semantic IR, JIT, and optional cached/prepared code obey the same
  machine contract. Missing optimized coverage exits before an invalid effect;
  ordinary execution remains available. Shared-IR agreement is not independent
  hardware evidence. Host pointers, compiler objects, native stacks, and resource
  handles are not authoritative serialized guest state.
- Use paraLLEl-RDP with its existing shader pipeline initially, Cranelift as the
  first CPU native backend, and the planned paraLLEl-RSP evaluation. Conditional
  alternatives do not become simultaneous mandatory backends.
- Keep desktop, Android, libretro, and headless adapters thin. Respect libretro's
  ownership of scheduling, presentation, audio buffering, and save delivery.
  Preserve ARM64/Android portability through early design and suitable PC-based
  build/execution checks. Additional product-device qualification is optional for
  now; it must not become a dependency of the PC delivery path.
  [Android Studio/AVD preparation](docs/TESTING.md#optional-android-development-on-the-pc)
  is optional and may be deferred; its installation or success is not a new gate.
- Keep automatic performance/quality decisions in the host/session policy. Only
  qualified controls may change. Preserve guest clocks, accuracy, required graphics
  work, memory effects, and event order. Manual preferences, learned starting hints,
  and effective session settings remain distinct. Unqualified live transitions
  stay unavailable or launch-only.
- Start with concrete modules and narrow contracts. Split crates for actual
  dependency/deployment boundaries. Do not add generic plugin frameworks,
  multi-console abstractions, or speculative compatibility scaffolding.
- Follow [limits and change boundaries](docs/ARCHITECTURE.md#limits-and-change-boundaries).
  Separate hardware/protocol constraints from host budgets; keep temporary
  capacities and dependency-specific representations out of durable contracts.
  Define exhaustion and compatibility behavior when the affected boundary is
  introduced, without making every internal choice configurable or public.
- Bound unsafe and foreign-code interfaces, document their safety obligations,
  and preserve dependency provenance.

## Dependency work

Before writing reusable infrastructure, inspect the standard library/tooling and
the existing capability owner's selected-version API, features, examples, and
relevant release notes. Reuse supported configuration, generators, diagnostics,
and integration facilities as well as library functions. Establish a concrete gap
before adding another dependency or custom mechanism; keep research proportional
to the task. Follow [the dependency workflow](docs/DEPENDENCIES.md#agent-workflow).

Add dependencies at their first real use and in the package that owns the work.
Qualify compatible inputs together, inspect material features/transitives/native
inputs, and verify the affected behavior. Adapters must own meaningful policy,
lifetimes, errors, or platform isolation; direct utility API use is acceptable.
An upgrade should reassess local patches and remove superseded code, scripts,
dependencies, and documentation while preserving accepted behavior and user data.
Explain the need, choice, work removed or made safer, integration boundary, and
evidence in the existing PR. Routine choices within approved scope proceed through
normal review without a separate approval ceremony. Candidate lists are not an
instruction to install everything or expand the current milestone.

## Delivery and verification

Follow the [development guide](docs/DEVELOPMENT.md) for independent review,
guarded merging, and continuous-runner cleanup. Every substantive agent-authored
or materially modified PR needs a fresh, independent, non-writing reviewer at
explicitly selected native **high reasoning effort**. The reviewer must not have
helped design or implement the candidate. Record the exact reviewed commit and
review settings/outcome in the PR. Normative policy changes require review too.
If the required reviewer/effort is unavailable, retain the merge blocker; do not
substitute self-review or claim that CI supplies independent review.

Use [meaningful behavioral tests](docs/TESTING.md), independent expectations,
reproducible diagnostics, and focused validation. Do not mirror implementation,
hardcode incidental output, add arbitrary coverage quotas, or run exhaustive
matrices without a concrete risk. Report actual native execution separately from
compilation or fallback-only success. Measure performance claims on identified
workloads; do not invent thresholds before baselines exist.

`Required` checks hygiene, workflows, formatting, lint, the headless build,
workspace tests, both RDP memory paths on Vulkan, Cargo dependency policy, and
Renovate configuration when a PR changes it
([CI contract](docs/DEVELOPMENT.md#ci-and-merge-contract)). Keep it present for
every PR and reject failed, canceled, missing, or unexpectedly skipped selected
work.
Keep the reviewed head steady during final checks and merge against its exact SHA.
Confirm the remote merge before disposing of any branch or worktree. Preserve
evidence, valuable files, and reusable caches; remove only owned disposable
resources. Report unfinished verification and cleanup separately.

## Product, cost, and contribution limits

Public repository setup and GPL-3.0-or-later original code are authorized.
Preserve third-party terms. No paid runners, paid capacity, new recurring service,
mandatory hosted backend, or automatic telemetry is authorized. Ordinary play
must remain offline and account-free. Development agents are not an in-app AI
requirement.

Preserve original games and saves. Do not commit copyrighted ROMs/BIOS, personal
saves, credentials, private diagnostics, or raw private conversations. Use
redistributable fixtures with provenance. Treat game-derived captures as private
unless separately cleared for publication. Keep development profiles isolated
from ordinary user data.

User instructions and existing authorization take precedence. Complete routine
reversible work without repeated approval. Remove superseded internal paths and
temporary workarounds in this pre-release foundation; preserve accepted product
requirements and establish explicit external compatibility before durable releases.
