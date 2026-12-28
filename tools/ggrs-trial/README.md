# GGRS trial

This tool tries [GGRS 0.13.0](https://crates.io/crates/ggrs/0.13.0) as the
session scheduler for Pinch64 cartridge sessions. It informs the M6-03
adoption decision in [#411](https://github.com/boburning/pinch64/issues/411).
The result is recorded in
[Multiplayer](../../docs/MULTIPLAYER.md#ggrs-trial) and in the
[dependency candidates][candidates].

GGRS adoption is deferred. This historical trial has its own Cargo
workspace and lock file, outside product builds, audits, CI and Renovate.
No package ships it. See [dependency coverage](../../docs/DEPENDENCIES.md#automation-coverage)
for alerts on the trial lock.

[candidates]: ../../docs/DEPENDENCIES.md#candidates-at-their-first-use

## What it checks

The expectation does not come from GGRS. A plain session runs the script
with no rollback and records the SHA-256 of each field's encoded
`CartridgeSnapshot`. The trial then compares each field's digest from its
last run with that record. Input delay shifts every port's entries by the
delay, and the ports stay at rest before the first entry, the same way
`pinch64 cartridge rollback --delay` works.

- `p2p` (the default) runs two peers in one process. Each peer has its own
  session and its own GGRS `P2PSession`. An in-memory transport delivers
  each packet a fixed number of loop turns later. Each connected port
  belongs to one peer, and that peer feeds the port's script entries as
  local input. The run continues until each peer has confirmed the last
  field and advanced once more.
- `--sync-test DISTANCE` runs one `SyncTestSession`. It rolls back by the
  check distance on every request and compares its checksums.

GGRS saves carry a desync checksum. The checksum is the first 16 bytes of
the snapshot's SHA-256. `--perturb FIELD` makes peer 1 run one extra field
before `FIELD` each time it runs that field, so the peers really diverge.
GGRS should then report the desync.

## Run it

Run from the root of a disposable copy of
[`c66946df`](https://github.com/boburning/pinch64/tree/c66946df4d1eef79f96cf99c3b2dacb264be9517)
from [#1729](https://github.com/boburning/pinch64/pull/1729). It includes the
trial and the input writer missing from the base revision in [Results](#results).
The rollback guest polls all four ports and folds every reply into RDRAM,
the picture and the audio. The shell example prints the directory to inspect
and remove when finished.

```sh
(
  set -e
  trial=$(mktemp -d)
  echo "Trial files in $trial"
  GGRS_TRIAL_INPUTS="$trial" cargo test --locked -p pinch64-headless \
    --test cartridge_run writes_the_ggrs_trial_inputs -- --ignored
  cargo run --release --locked --manifest-path tools/ggrs-trial/Cargo.toml -- \
    "$trial/history.z64" "$trial/history.script" --fields 48 --latency 2
)
```

Expect `"matched":true` and no divergence for either peer.

For a new experiment on a later revision, local dependencies may require
lock changes. In a separate copy, run `cargo metadata --format-version 1`
in `tools/ggrs-trial`. Review the lock diff and rerun
`cargo deny --config ../../deny.toml check`. See the [original findings](#results)
before using the trial. Record new results with their revision.

| Option | Default | Meaning |
| --- | --- | --- |
| `--fields N` | required | Fields to compare |
| `--owner PORT=PEER` | port 1 on peer 0, other ports on peer 1 | The peer that owns a port |
| `--latency TURNS` | 2 | Loop turns before a packet arrives |
| `--max-prediction N` | 8 | GGRS prediction window |
| `--input-delay N` | 0 | GGRS input delay, the same on both peers |
| `--sparse` | off | GGRS sparse saving |
| `--desync-interval N` | 1 | Fields between desync checks. 0 turns off the checks and the checksums |
| `--perturb FIELD` | none | Make peer 1 diverge at `FIELD` |
| `--sync-test DISTANCE` | p2p | Run a sync-test session instead |

The tool prints one JSON report. It has `matched` and, for each peer,
`first_divergence` and the request counts and times. It exits with 1 when a
peer differs from the plain run, when GGRS reports a desync that
`--perturb` did not ask for, or when a sync-test finds a checksum mismatch.
It exits with 2 for bad arguments, including p2p options with
`--sync-test` and a peer that owns no connected port. The guest
must not need the RDP, because the trial runs without a renderer.

## Results

These results come from commit `e72e7d61` plus this tool, a release build on
a 4-vCPU cloud host, one run for each row, 48 fields, ports 1 to 4
connected. They are the history guest's costs, not a retail workload's.

- Every layout matched the plain run on both peers, and GGRS reported no
  desyncs. The 17 layouts were sync-test at distance 2 and 7, latency 1,
  2, 3, 5 and 8 turns, prediction windows of 2 and 3, sparse saving, input
  delay 2 and 6, desync checks off, and three different port owners, with
  one peer owning three ports.
- Five layouts reached the prediction limit, and each peer stalled on the
  same number of turns. With latency 5 and a window of 3 it was 48 turns,
  with or without sparse saving. With latency 8 it was 168 turns with a
  window of 2 and 6 with the default window of 8. Latency 4 with input
  delay 2 stalled on 2 turns. All of them matched. At the limit GGRS does
  not advance, sometimes after a rollback in the same turn. Without sparse
  saving it still asks for a save, with its checksum: 219 saves for 85
  advances at latency 8 with a window of 2.
- With `--perturb 20`, peer 1 first differed at field 20. Both peers
  reported 23 desyncs with checks on every field, or 5 with checks every 4
  fields. With checks off, GGRS reported nothing and only the trial's own
  comparison found the divergence. After a desync, GGRS reports an event and
  keeps running. The application must stop the session itself.
- At latency 2, peer 0 ran 120 advances, 86 saves and 35 loads. The
  reference `pinch64 cartridge rollback` with ports 2 to 4 two requests late
  ran 48 requests plus 70 replays, 83 checkpoints and 35 restores. The
  schedules are about the same.
- Each operation took about the same time as in the reference: an advance
  0.6 to 1.1 ms, a save 0.7 to 1.9 ms, and a load 0.7 to 1.7 ms. The load
  borrows the saved state through `GameStateCell::data`. `load` would clone
  the 6 MB snapshot.
- Desync checksums were the largest cost. Encoding and hashing the
  snapshot took 5 to 11 ms for each save, about a third of it encoding.
  GGRS asks for the checksum when it saves a state, before it knows which
  states it will check. So each save pays for it, even with longer check
  intervals. At latency 5, checksums made peer 1's work 1.7 to 2.7 s
  instead of 0.5 s.

At the trial revision, `cargo deny --config ../../deny.toml check` in
`tools/ggrs-trial` (cargo-deny 0.22.3) reported three errors for this graph.

- `instant` 0.1.13 is unmaintained (RUSTSEC-2024-0384), and no safe upgrade
  exists.
- `bincode` 1.3.3 is unmaintained (RUSTSEC-2025-0141).
- `instant` uses BSD-3-Clause, which is compatible with GPL-3.0-or-later
  but is not on the allow list.

GGRS itself uses MIT OR Apache-2.0. 0.13.0, released on June 26, 2026, was
still the newest release when the trial ran in December 2026.

## Not covered

- Real sockets, packet loss and reordering, and the time-sync and
  frame-advantage behavior under real clocks
- Disconnects. A disconnected endpoint's handles get default input from then
  on, and GGRS cannot rejoin them.
- Changing the input delay during a session (`set_input_delay`)
- Rendered guests, the native engines, audio, saves and rumble. The
  [rollback reference](../../docs/TESTING.md#rollback-reference) covers
  publication of confirmed effects.
- Retail workloads
