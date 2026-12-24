# Behavior specification

These Gherkin files describe what Pinch64 does for players, frontends and
developers, how it fails, and the qualities it must keep. They summarize the
guides. **The linked guide owns each contract.** If a scenario and its guide
disagree, follow the guide and correct the scenario.

The files are documentation. No step definitions or test runner read them, so
a scenario is not evidence that its behavior was tested. See
[evidence and independent expectations](../TESTING.md#evidence-and-independent-expectations).

## Status of a scenario

Every scenario has exactly one of these tags, on itself or on its rule.

| Tag | Meaning |
| --- | --- |
| `@implemented` | The owning guide describes this as current behavior, limits and refusals included. |
| `@unqualified` | It exists, but its guide says that required evidence is missing. Don't advertise it. |
| `@target` | An accepted requirement that has not been shown to be met. |
| `@planned` | Approved for later or deferred. It does not exist. |

If a guide describes a behavior and also records that evidence for it is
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

## Keep it current

Change the guide first, then the scenario in the same pull request. Name the
guide in the `Sources` comment at the top of the file. Quote interface texts as
the player shows them. Don't add a number, a hardware rule or a support claim
that no guide states. When planned work ships, move its scenario to the area it
belongs to and change its tag. Only work that a guide already approves may enter
[planned](planned.feature); proposals stay in issues.
