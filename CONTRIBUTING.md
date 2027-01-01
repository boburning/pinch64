# Contributing to Pinch64

Pinch64 is a Rust N64 emulator under active development, with standalone desktop,
Android, headless, and first-class libretro interfaces over one machine core.

## Choose and deliver work

The [documentation index](docs/README.md) links the shared engineering contracts.
[Issues](https://github.com/boburning/pinch64/issues) and
[Project #3](https://github.com/users/boburning/projects/3) hold live work,
ownership, dependencies, and acceptance.

1. Check [AGENTS.md](AGENTS.md), the [live priorities and next-task query](docs/WORK_SELECTION.md),
   and the selected issue. Use [claim and handoff](docs/DEVELOPMENT.md#claim-and-hand-off-a-slice)
   to check a ready slice for overlap and make your ownership visible.
2. Work in an owned checkout. Use [focused tests](docs/TESTING.md#choose-the-smallest-useful-boundary)
   with independent expectations. [Update affected guidance](docs/README.md#keeping-guidance-current)
   alongside changed behavior.
3. Follow the accepted target branch's [review policy](docs/DEVELOPMENT.md#independent-review).
   For substantive work, normally push the checked candidate for independent
   review and resolve findings before opening the PR. Open earlier if review
   needs hosted results or collaborators need the PR.
4. Link the issue in the [PR](.github/PULL_REQUEST_TEMPLATE.md). Use a
   [descriptive title](docs/DEVELOPMENT.md#pr-titles-and-commit-messages)
   and `Refs #…` while acceptance is open. Follow the
   [CI, merge and cleanup contract](docs/DEVELOPMENT.md#ci-and-merge-contract).

Humans and AI-assisted contributors share responsibility for provenance,
verification, and review.

## Contributing upstream

Consider upstream work when necessary Pinch64 engineering produces a useful
correction, test, documentation improvement or independently reproducible finding.
Use the [dependency guidance](docs/DEPENDENCIES.md#upstream-findings) to choose
between contribution, compatible adoption, local ownership, deferral and no action.
This is not a required investigation for every issue or PR.

Before preparing a submission, check the destination's current contribution and
AI policies and the rights for each patch and test, including original additions.
Follow restrictions on generated work, disclosure and the human's own
communication. Review or rewriting does not make prohibited work eligible.

Internal research and local preparation do not authorize external publication,
maintainer contact, contributor agreements, rights certifications or commitments.
Use existing explicit owner authorization within its scope; otherwise prepare a
concrete, reviewable proposal before requesting it. Name one responsible submission
owner for authorized follow-up and coordinate runners through the
[existing claim](docs/DEVELOPMENT.md#claim-and-hand-off-a-slice). Recheck for
duplicates before posting; after an uncertain write, read current state before
retrying. Do not accept a CLA or certify another person's rights on their behalf.

Handle suspected security findings through [private coordination](SECURITY.md).
Keep their details and reproducers out of public claims, issues, documentation
and site evidence while triage and disclosure remain unresolved.

## Build and test

Start with [headless setup](docs/DEVELOPMENT.md#bootstrap-and-build-inputs) or
choose your [test, diagnostic or benchmark](docs/README.md#build-and-verify).
The [CI workflow](.github/workflows/ci.yml) owns the exact hosted checks.
[Testing](docs/TESTING.md#current-host-verification-scope) defines the evidence
for host-specific, feature, and release claims.

Before adding dependencies or reusable infrastructure, inspect the existing
owner's supported API and follow the [dependency policy](docs/DEPENDENCIES.md#agent-workflow).

## Files, privacy, costs, and license

Preserve original games and saves. Use first-party synthetic or appropriately
licensed fixtures. Never commit copyrighted ROMs/BIOS, personal saves, credentials,
private conversation archives, or unreviewed game-derived captures. Identify
external game runs by exact revision and content identity, subject to the
[compatibility evidence publication rules](docs/TESTING.md#compatibility-evidence-levels).
Technical knowledge about a game, such as metadata, code maps, original adapters and
preparation recipes, can be contributed with its provenance and compatible terms under
[D33's publication rule](docs/DECISIONS.md#january-1-2027-publishing-technical-knowledge).
That rule does not cover copied assets, a game's own code or substantial translated game code.
Keep explicit diagnostic exports separate from automatic collection. No automatic
telemetry, mandatory account/backend, paid runner, paid capacity, or new recurring
service is authorized.

The release and distribution budget is **$0 upfront and $0 recurring**. Paid
developer enrollment, certificates, hosting, updater services, CI capacity and
required hardware purchases are outside the approved plan. Use existing resources
and free services within their limits. Free signing or distribution programs are
conditional opportunities, not assumed release prerequisites. If qualification
needs unavailable resources, defer the affected scope and retain its acceptance
requirements. See the [release plan](docs/IMPLEMENTATION_PLAN.md#package-and-updater-qualification).

Original Pinch64 code uses **GPL-3.0-or-later**. By contributing, you confirm the
right to provide your contribution under that license. Preserve third-party
licenses and provenance. See [LICENSE](LICENSE), [COPYING.md](COPYING.md), and the
[dependency policy](docs/DEPENDENCIES.md#versions-provenance-and-patches) for the
revisions and files actually incorporated and the requirements of a release artifact.
