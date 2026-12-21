# Archived Slint qualification experiment

Pinch64 retained Qt Quick under D13 after [PR #1000](https://github.com/boburning/pinch64/pull/1000).
The December 18 owner-approved [Slint migration](../../docs/SLINT_MIGRATION.md)
supersedes that direction. Stop new Qt-specific product work and follow the
current plan under [#370](https://github.com/boburning/pinch64/issues/370).
The comparison is complete and the isolated executable, adapter, build inputs
and lockfile have been retired. This directory retains the dated research and
raw evidence; it is not a maintained Cargo workspace or a second product UI.
The [archived Qt player guide](https://github.com/boburning/pinch64/blob/99d88dce01208e87186348cb3e2c3f48485e5635/frontend/qt/README.md)
describes the former frontend. Use the [Slint player guide](../../crates/pinch64-slint/README.md)
for current builds. Keep this retired probe out of the maintained frontend.

The [assessment](../../docs/audits/2026-12-13-frontend-reassessment.md)
records the earlier decision. The [integrated verification](https://github.com/boburning/pinch64/pull/1000#issuecomment-7706957139)
completed the prerequisite for retirement. This cleanup does not extend the
recorded native, physical-device, accessibility or distribution acceptance.

## Reproduce a historical run

Check out the complete repository at the revision appropriate to the evidence,
then follow that revision's build instructions and pinned submodule/toolchain
inputs. Use an isolated checkout and disposable profiles. Copying only the probe
into current main would mix its private ABI, worker and fixture inputs with
another revision and would not reproduce the recorded result.

| Evidence scope | Preserved source and instructions |
| --- | --- |
| December 13 Linux software-rendered journeys | [Source](https://github.com/boburning/pinch64/tree/401eccd4dbf381abe71942bcd6537a5b1940610e/frontend/slint-qualification) and [build/run instructions](https://github.com/boburning/pinch64/blob/401eccd4dbf381abe71942bcd6537a5b1940610e/frontend/slint-qualification/README.md) at `401eccd4dbf381abe71942bcd6537a5b1940610e`. |
| December 14 repaired native Windows comparison | [Source](https://github.com/boburning/pinch64/tree/32de1a0b7c6630043344ad31941f4d59dc5d7933/frontend/slint-qualification) and [native build/run instructions](https://github.com/boburning/pinch64/blob/32de1a0b7c6630043344ad31941f4d59dc5d7933/frontend/slint-qualification/README.md#native-rendering-trial) at `32de1a0b7c6630043344ad31941f4d59dc5d7933`; [final reviewed Windows record](https://github.com/boburning/pinch64/blob/6d3a21c9ba91f31832bd4781e834839a2f60234e/frontend/slint-qualification/WINDOWS.md) and [post-repair paired results](https://github.com/boburning/pinch64/pull/1000#issuecomment-7705815247). |
| Merged-source integration verification | [Complete merged tree](https://github.com/boburning/pinch64/tree/e6346eb3c74084f2896d1654caa9bf81a144d9de), [probe instructions](https://github.com/boburning/pinch64/blob/e6346eb3c74084f2896d1654caa9bf81a144d9de/frontend/slint-qualification/README.md), and [verification record](https://github.com/boburning/pinch64/pull/1000#issuecomment-7706957139) for `e6346eb3c74084f2896d1654caa9bf81a144d9de`. |

These revisions have different scope. Earlier Windows timings predate the
callback ownership repair; use the repaired source for that comparison. Merged
verification establishes the scoped journeys, not new paired performance data.
The historical dependency graphs retain their recorded advisory and license
policy failures; none was adopted into the product by this experiment.

## Preserved evidence

- [Linux execution record](EVIDENCE.md), including interrupted/unavailable paths,
  independent save expectations and repaired regressions.
- [Windows follow-up](WINDOWS.md), with host/API scope, reproduction method,
  original measurements and the callback repair boundary.
- [Dependency review](DEPENDENCIES.md), including the separate Windows refresh.
- [Original evidence manifest](evidence/manifest.json), [native run summaries](evidence/windows.json),
  and the other JSON/PNG records in [evidence/](evidence/).

Raw evidence and its historical hashes are preserved. The original manifest
identifies December 13 inputs; it does not describe current main or these
updated archival documents. Keep each measurement and hash attached to its
recorded source rather than recalculating it after retirement.

Carry reusable shared-service work into the migration through its existing owners. Physical input
and interaction qualification remain with [#35](https://github.com/boburning/pinch64/issues/35) and
[#370](https://github.com/boburning/pinch64/issues/370), the observed startup audio gap with
[#11](https://github.com/boburning/pinch64/issues/11), and delivered packages with
[#41](https://github.com/boburning/pinch64/issues/41). The approved migration now
owns replacement acceptance; these archived results retain their original scope
and do not qualify the new implementation.
