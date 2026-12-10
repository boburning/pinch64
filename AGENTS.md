# Working on Pinch64

Pinch64 is an N64 emulator. The repository and executable are `pinch64`, crates
use `pinch64-`, the libretro binary stem is `pinch64_libretro`, and the app
namespace is `io.github.boburning.pinch64`.

## Start and track work

Read the current issue, applicable instructions, and affected contracts. Use
the [documentation index](docs/README.md) to find the relevant architecture,
decisions, plan, testing, and dependency guidance. Follow the
[evidence-first work loop](docs/DEVELOPMENT.md#evidence-first-work) and
[instruction trust rules](docs/DEVELOPMENT.md#instruction-trust-and-policy-changes).
Reuse current orientation and evidence under the
[runner lifecycle](docs/DEVELOPMENT.md#continuous-runner-lifecycle).

[GitHub Issues](https://github.com/boburning/pinch64/issues) and
[Project #3](https://github.com/users/boburning/projects/3) own live priorities,
dependencies, and status. Keep stable work-package IDs and explicit acceptance
when [grouping delivery](docs/DEVELOPMENT.md#work-tracking-and-integration).
Follow the [slice claim workflow](docs/DEVELOPMENT.md#claim-and-hand-off-a-slice).
Triage [dependency updates and alerts](docs/DEPENDENCIES.md#updates-and-verification)
as part of normal work. Classify issues and request status moves under the
[label policy](docs/DEVELOPMENT.md#labels-and-issue-metadata). Check supported
capabilities before adding a
[dependency or reusable mechanism](docs/DEPENDENCIES.md#agent-workflow).

## Architecture and evidence

Preserve one instance-owned machine, deterministic guest time, explicit
unfinished operations, and complete guest state and visibility at observation
boundaries. Keep reference CPU/RSP diagnostics independent of compiler, GPU,
and UI. All shared-machine execution paths obey the same guest contract and
exit unsupported optimized work before invalid effects. D30 native-service
research must establish ordinary-machine continuation or declare a separate
runtime contract. Shared semantics cannot supply independent expectations.

Keep frontend and host policy outside the guest machine. Respect libretro's
frontend ownership, preserve ARM64/Android portability, and keep unsafe and FFI
boundaries narrow and documented. Follow the
[architecture and tradeoff priorities](docs/ARCHITECTURE.md#engineering-tradeoffs),
[approved delivery choices](docs/DECISIONS.md), and
[limits and change boundaries](docs/ARCHITECTURE.md#limits-and-change-boundaries).
Use [focused tests and independent expectations](docs/TESTING.md). Capable
authorized runners can supply applicable execution evidence. Follow the
[host qualification scope](docs/TESTING.md#current-host-verification-scope) for
PC-specific evidence and report any unverified host or backend separately.

## Review and delivery

Use the accepted target-branch [review policy](docs/DEVELOPMENT.md#independent-review),
including on policy PRs. Substantive changes need independent, non-writing
review. Consequential emulator and policy changes default to high effort.
Record the exact candidate and base, native settings, and outcome. Keep merge
pending when qualifying review is unavailable.

Follow the [CI and merge contract](docs/DEVELOPMENT.md#ci-and-merge-contract) for
`Required`, relevant integration evidence, and guarded squash merge against the
reviewed head. Confirm the remote merge and finish
[post-merge checks and owned-resource cleanup](docs/DEVELOPMENT.md#complete-a-merged-pr).
Feature and release acceptance have their own evidence.

## Cost, privacy, and contribution limits

Preserve offline, account-free play, original games and saves, and third-party
license and fixture provenance. Keep credentials, copyrighted ROMs/BIOS,
personal saves, private diagnostics, and raw private conversations out of Git.
Use isolated development profiles. No paid capacity, new recurring services,
mandatory hosted backend, or automatic telemetry is authorized. Original code
uses GPL-3.0-or-later. Complete authorized routine work autonomously.
