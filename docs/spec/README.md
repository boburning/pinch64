# Behavior specification

**Research material, not a current specification.** The original Gherkin catalogue
recorded what the guides said Pinch64 does for players, frontends and developers
at one revision. It was written to derive and test an
[idealized architecture](../audits/2026-12-24-architecture-proposal.md), and is
preserved through the immutable revision links below as the dated baseline of that
[assessment](../audits/2026-12-24-architecture-assessment.md). The working files
have received partial updates since then; they do not describe one fully
revalidated revision.

- **They may differ from the current behavior.** The guides linked from the
  [task index](../README.md) own the current contracts. If a scenario and its
  guide disagree, follow the guide.
- **They are documentation.** No step definitions or test runner read them.
  That a file parses says nothing about whether its behavior is correct or
  tested. See [evidence and independent expectations](../TESTING.md#evidence-and-independent-expectations).
- **They aren't requirements.** A scenario can record an incidental choice or
  a limitation. Writing it down here doesn't make it permanent.

## Revisions

| Revision | What it is |
| --- | --- |
| [`640733e0`](https://github.com/boburning/pinch64/tree/640733e080e4f3fd8c6d00307810948d37021b34) | The `main` that the guides and code were read at, December 24, 2026 |
| [`74a085d7`](https://github.com/boburning/pinch64/tree/74a085d739b66038a4126864a082b7bbd8ef3d79/docs/spec) | The catalogue that the architecture proposal was derived from: 358 scenarios. Use this link to reproduce it |
| [`d28a89f6`](https://github.com/boburning/pinch64/commit/d28a89f68d35f57d91d9ae61284b5522c6a18a8b) | Correction: a cancelled open and a late Escape are two scenarios |
| [`1fed32ca`](https://github.com/boburning/pinch64/commit/1fed32ca78444367c3e30cc8bcdb4b302d107d27) | Later behavior: the save versions kept since #1959 |
| [`59e4b081`](https://github.com/boburning/pinch64/commit/59e4b081fa5ddfeb5f2522fc3bab04f9c7b3c3a7) | Correction: an old invitation, a late Escape and the limits of save history |

These links identify the original research and its early corrections. Later
feature changes also edited the working files; their history is in Git.
Those partial edits are not a complete refresh against a single revision.
Use the linked catalogue revision to reproduce the original assessment, and
the owning guides for current behavior.

## Status of a scenario

Every scenario has exactly one of these tags, on itself or on its rule. A tag
describes the snapshot. It is not a current certification.

| Tag | Meaning at the snapshot |
| --- | --- |
| `@implemented` | The owning guide described this as its behavior, limits and refusals included. |
| `@unqualified` | It existed, but its guide said that required evidence was missing. |
| `@target` | An accepted requirement that had not been shown to be met. |
| `@planned` | Approved for later or deferred. It did not exist. |

If a guide described a behavior and also recorded that evidence for it was
missing, `@unqualified` wins.

Other tags describe the kind of scenario: `@journey` for a whole task, `@edge`
for failures and limits, `@nfr` for a quality requirement. Area tags such as
`@desktop`, `@libretro` and `@headless` name the surface.

## Files

| Area | File |
| --- | --- |
| Whole tasks from start to finish | [journeys](journeys.feature) |
| Starting, profiles and portable mode | [launch-and-profile](launch-and-profile.feature) |
| Files, archives and loading limits | [open-content](open-content.feature) |
| Recent games, games folder, favorites, pictures | [home-library](home-library.feature) |
| Keyboard, gamepads, shortcuts | [controls](controls.feature) |
| Speed, frame advance, picture, screenshots | [speed-and-display](speed-and-display.feature) |
| Memory, ports, Paks, Transfer Pak | [hardware-setup](hardware-setup.feature) |
| Cartridge saves, cards, copies, recovery | [progress](progress.feature) |
| Save states and continuing | [save-states](save-states.feature) |
| BPS patches and GameShark codes | [patches-and-cheats](patches-and-cheats.feature) |
| Playing from two computers | [rooms](rooms.feature) |
| Other launchers and exit statuses | [launcher-integration](launcher-integration.feature) |
| Messages and diagnostics reports | [problem-reporting](problem-reporting.feature) |
| RetroArch and other libretro frontends | [libretro](libretro.feature) |
| Headless, GDB, SDL and Android diagnostics | [developer-tools](developer-tools.feature) |
| Boot, determinism, snapshots, save hardware | [guest-machine](guest-machine.feature) |
| Performance, reliability, security, privacy, accessibility | [quality-requirements](quality-requirements.feature) |
| Packages, releases and the public site | [packages-and-site](packages-and-site.feature) |
| Approved later work and product boundaries | [planned](planned.feature) |

## Upkeep

**Changes to Pinch64 don't have to update these files.** Change the guide.

- **Refresh the snapshot on purpose,** when another investigation needs it.
  Read the guides at one revision, correct the whole catalogue against it, and
  add that revision to the table above. The rules of the first pass still
  apply: name the guide in the `Sources` comment, quote interface texts as the
  player shows them, and add no number, hardware rule or support claim that no
  guide states.
- **Maintain a scenario only for an ongoing use.** None has one yet. The
  [assessment](../audits/2026-12-24-architecture-assessment.md#6-the-gherkin-catalogue)
  lists the candidates, which tests cover them already and when a
  maintained set would be worth it. Such a set goes in a separate folder,
  `docs/spec/maintained/`, and is tagged `@maintained`. Each scenario there
  names its owning contract and the automated test or manual procedure that
  checks it. Whoever changes that contract then updates the scenario too.
