# QUIC trial

This tool tries [Quinn 0.11.12](https://crates.io/crates/quinn/0.11.12)
(QUIC over rustls 0.23 with TLS 1.3) as the transport between two
Pinch64 processes. It is the first slice of M6-04 in
[#412](https://github.com/boburning/pinch64/issues/412). The result is
recorded in [Multiplayer](../../docs/MULTIPLAYER.md#quic-trial) and in the
[dependency candidates][candidates].

The tool has its own Cargo workspace and lock file, as the
[GGRS trial](../ggrs-trial/README.md) does. The product workspace does not
build, lock or audit it. CI does not run it, Renovate does not update it,
and no package ships it. Quinn stays out of every default build until there
is evidence for adoption. To rerun it on a newer commit, refresh the lock
with `cargo update`, rerun `cargo deny` as shown below and record the new
commit. A security alert on this lock file affects no shipped build.

[candidates]: ../../docs/DEPENDENCIES.md#candidates-at-their-first-use

## What it checks

Each peer is its own process with its own cartridge session. The host
listens and the guest connects, both on loopback.

- **Identity.** Each peer has a self-signed certificate (`keygen`). Each
  side pins the other's certificate by SHA-256, the way an invitation would
  carry it. TLS 1.3 checks the signatures, so a peer must also hold the
  pinned certificate's key. The host requires a client certificate.
- **Setup.** On one bidirectional stream, the guest sends its ports, its
  input delay and its [session contract](../../docs/MULTIPLAYER.md#deterministic-session-contract)
  (written by `pinch64 cartridge rollback --delay --contract-out`). The
  host compares them with its own and answers `welcome`, with its ports and
  a session epoch, or `refused`, with one reason per line. The setup
  message is read up to 64 KiB.
- **Inputs.** Each peer sends its own ports' entries as QUIC datagrams.
  A datagram carries the epoch, up to 32 consecutive entries starting at
  the first one the other peer has not acknowledged, and the sender's own
  acknowledgement (see `src/wire.rs`). The receiver rejects a datagram with
  another version or epoch, a length that does not fit the agreed ports, a
  count above 32, or entries or an acknowledgement past the session's end.
  An entry it already holds is counted as stale. A different entry for the
  same request ends the session.
- **Schedule.** Request `r` runs every port's entry `r - DELAY`, and every
  connected port is at rest before the first, as with
  `pinch64 cartridge rollback --delay`. A peer that lacks the other's entry
  waits, resending every 5 ms, for up to `--timeout-ms` (10 s by default).
  Peers are not paced to 60 Hz: each runs as fast as it can.

The expectation does not come from the transport. `pair` runs one plain
session that applies the script with the same delay, records the SHA-256 of
each field's encoded `CartridgeSnapshot`, starts both peers, and compares
each peer's field digests with it.

Fault injection is in the sender: `--drop P` drops a fixed P% of input
datagrams, chosen by sequence number; `--reorder` holds every other
datagram back until after the next one; `--noise` (guest only, in `pair`)
follows each datagram with one the host must reject, cycling through
another epoch, an extra byte and entries past the end.

## Run it

The inputs are the history guest and script from the rollback tests, as
for the GGRS trial. The contract comes from the product binary with the
same delay:

```sh
GGRS_TRIAL_INPUTS=/tmp/qin cargo test -p pinch64-headless \
  --test cartridge_run writes_the_ggrs_trial_inputs -- --ignored
cargo run --release -p pinch64-headless -- cartridge rollback --fields 48 \
  --input /tmp/qin/history.script --late 2=2 --delay \
  --contract-out /tmp/qin/delay2.contract /tmp/qin/history.z64
cd tools/quic-trial
CARGO_TARGET_DIR=/tmp/quic-target cargo build --release --locked
/tmp/quic-target/release/pinch64-quic-trial pair /tmp/qin/history.z64 \
  /tmp/qin/history.script /tmp/qin/delay2.contract --work /tmp/qw \
  --fields 240 --delay 2 --host-ports 1 --guest-ports 2,3,4
```

`pair` prints one JSON line. For a session it gives `matched` and each
peer's report: its datagrams sent, dropped, received and rejected, stale
entries, stalls (requests that waited for the other peer) and their time,
QUIC's round-trip estimate, setup time and emulation time. With
`--case guest-key`, `host-key`, `other-contract`, `other-delay` or
`port-overlap` the guest is wrong in that way. `refused` is then true only
when both peers exit 1 before any field and report no session.

## Results

Commit: the one that adds this README. Host: 4-vCPU cloud container, Linux,
IPv4 loopback, release build, history guest (all four ports connected),
one run each.

| Run | Delay | Ports (host / guest) | Faults | Matched |
| --- | --- | --- | --- | --- |
| d1 | 1 | 1 / 2,3,4 | none | yes |
| d2 | 2 | 1 / 2,3,4 | none | yes |
| d4 | 4 | 1 / 2,3,4 | none | yes |
| split | 2 | 1,2 / 3,4 | none | yes |
| drop10 | 2 | 1 / 2,3,4 | 10% dropped | yes |
| drop30 | 2 | 1 / 2,3,4 | 30% dropped | yes |
| drop50 | 2 | 1 / 2,3,4 | 50% dropped | yes |
| reorder | 2 | 1 / 2,3,4 | reordered | yes |
| drop30r | 2 | 1 / 2,3,4 | 30% dropped and reordered | yes |
| noise | 2 | 1 / 2,3,4 | 10% dropped, guest noise | yes |

All runs were 240 fields. Both peers matched the plain run at every field
and finished holding all of the other's entries.

- Setup (QUIC and TLS handshake, then the contract exchange) took 5 to
  8 ms.
- With 50% loss the longest wait for an entry was 104 ms, and with 30% loss
  58 to 108 ms.
- In the noise run the host rejected all 215 noise datagrams and the
  session still matched.
- The stall and round-trip figures mostly measure the two unpaced peers
  running at different speeds. A peer reads the socket only between fields,
  so the round-trip estimate reached 1 to 15 ms even on loopback. They are
  not real-time latency measurements.

Every refusal case ended with both peers exiting 1 before the session:

| Case | Reason given |
| --- | --- |
| guest-key | The host rejects the client certificate: "the peer's certificate is not the pinned one". |
| host-key | The guest rejects the server certificate with the same reason. |
| other-contract | "another CPU engine: here `cpu reference`, the peer `cpu native`" |
| other-delay | "another input delay: here 2, the peer 3" |
| port-overlap | "the peers must own the connected ports 1,2,3,4, each once" |

The trial's own checks: `cargo test --release` (4 tests of the datagram
format, the entry store and the drop choice),
`cargo clippy --release --all-targets` and `cargo fmt --check`.

`cargo deny --config ../../deny.toml check` (cargo-deny 0.22.3) found no
advisories. It reports four license errors, because these licenses are not
on the repository's allow list: `ring` 0.17.14 (Apache-2.0 AND ISC),
`rustls-webpki` 0.103.17 (ISC), `untrusted` 0.9.0 (ISC) and `subtle` 2.6.1
(BSD-3-Clause). All four are compatible with GPL-3.0-or-later. rustls
0.23.49 deprecates its `ring` provider because it has no post-quantum key
exchange. The trial uses it anyway, to keep the C and assembly build small.
Its default `aws-lc-rs` provider would bring `aws-lc-sys` 0.48.0 (ISC,
Apache-2.0, MIT and BSD-3-Clause terms), whose build needs to be measured
on every target before it is adopted.

## Not covered

- IPv6, real networks, firewalls and address changes.
- Pacing to 60 Hz, and latency under a real network profile.
- Three or four peers, and host-routed against direct topologies (the next
  slice).
- Rollback over the transport. The trial runs delay sessions only.
- Rendering, native engines, Windows, macOS and Android.
- Reconnection and session recovery (M6-05, #413).
