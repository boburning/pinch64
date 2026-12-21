# QUIC trial

This tool tries [Quinn 0.11.12](https://crates.io/crates/quinn/0.11.12)
(QUIC over rustls 0.23 with TLS 1.3) as the transport between two to four
Pinch64 processes. It holds the first two slices of M6-04 in
[#412](https://github.com/boburning/pinch64/issues/412): two peers, then
rooms of three and four, host-routed or directly linked. The result is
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

Each peer is its own process with its own cartridge session, on loopback.
A peer accepts links from some peers and connects to others:

- **Host-routed** (`--topology routed`): the first peer, the host, accepts
  a link from every other peer and relays. On each link it sends every
  connected port but that guest's own, passing new entries on as soon as
  they arrive. A guest has one link.
- **Direct** (`--topology direct`): every pair of peers has a link. Each
  peer connects to every earlier peer and accepts the later ones, and sends
  only its own ports.

- **Identity.** Each peer has a self-signed certificate (`keygen`). Each
  side of a link accepts only the certificates of the room's other peers,
  pinned by SHA-256, the way an invitation would carry them. TLS 1.3 checks
  the signatures, so a peer must also hold a pinned certificate's key. An
  accepting peer requires a client certificate. Any pinned peer may take
  any link: the trial does not bind a pin to a seat.
- **Local checks.** Before connecting, each peer checks that its own
  contract file describes the session it runs: the `program` line must
  match the image, the `ports` line the script's connected ports, and the
  `timeline` line `--delay`. A script whose connected ports change during
  the session is refused. The `core`, `host`, `renderer` and other lines
  are taken from the file as written, so the trial trusts that the file came
  from the same build.
- **Setup.** On one bidirectional stream per link, the connecting peer
  sends its ports, its input delay, its session length and its
  [session contract](../../docs/MULTIPLAYER.md#deterministic-session-contract)
  (written by `pinch64 cartridge rollback --delay --contract-out`). The
  accepting peer waits for every link it accepts, checks that the room's
  ports fit, then answers them all:
  `welcome`, with the ports it will send on that link and a link epoch, or
  `refused`, with one reason per line. If one peer is refused, the others
  are told "another peer was refused". A host-routed host therefore checks
  the whole room before any peer boots. A direct room cannot promise that:
  a peer that has already been answered boots, and a link that fails later
  between two other peers ends its session instead (see below). The connecting peer checks that
  the welcome's ports are not its own and not heard on another link. Last,
  each peer checks that its own ports and those of its links cover every
  connected port once. The setup message is read up to 64 KiB.
- **Inputs.** Each link carries QUIC datagrams in both directions. A
  datagram carries the link epoch, the sender's acknowledgement of each
  port it hears on the link, and, for each port it sends there, up to 32
  consecutive entries from the first one the other peer has not
  acknowledged (see `src/wire.rs`). Each port has its own window, so a
  relay passes an entry on without waiting for the other ports' entries of
  the same request. The receiver rejects a datagram with another version or
  epoch, a length that does not fit the link's ports, a
  count above 32, or entries or an acknowledgement past the session's end.
  An entry it already holds is counted as stale. A different entry for the
  same request and port ends the session. The machine runs on its own
  thread, so a peer keeps serving its links during a field.
- **Schedule.** Request `r` runs every port's entry `r - DELAY`, and every
  connected port is at rest before the first, as with
  `pinch64 cartridge rollback --delay`. A peer that lacks an entry waits
  for up to `--timeout-ms` (10 s by default). A peer resends on a link
  whenever it has sent nothing on it for 5 ms. With `--pace-hz 60` each peer
  starts request `r` no earlier than `r / 60` s after its setup ended;
  without it, each runs as fast as its entries arrive.
- **Booting.** A peer prints `booted` once setup ends, so the driver can
  tell a refusal from a session that failed later.
- **Latency.** Each peer records, on the host's clock, when it made each
  of its own entries and when each other port's entry first arrived. The
  driver turns these into one-way latencies, split into entries that
  crossed one link and entries a host relayed between two guests. All peers
  share one clock only because they run on one host.
- **Finish.** After its last field, a peer keeps sending and acknowledging
  until, on every link, both peers hold every entry the link carries. Then
  it sends its acknowledgements three more times. It closes its links with
  code 2 only when every link is complete, and with code 1 otherwise. On an
  error after setup a peer asks for a close with code 1, but it may exit
  before the close is sent; its peers then time out. Code 0 is not used,
  because Quinn sends it when a connection is dropped without a close. A
  close with code 2 from the other peer counts as its final
  acknowledgement on that link. A peer exits 0 only after a complete
  session.

The expectation does not come from the transport. `room` runs one plain
session that applies the script with the same delay, records the SHA-256 of
each field's encoded `CartridgeSnapshot`, starts the peers, and compares
each peer's field digests with it.

Fault injection is in the sender: `--drop P` drops a fixed P% of input
datagrams on each link, chosen by sequence number and seeded differently
for each peer and link; the final acknowledgements are exempt. `--reorder`
holds every other datagram on a link back until after the next one;
`--noise` (last peer only, in `room`) follows each datagram with one the
receiver must reject, cycling through another epoch, an extra byte and
entries past the end.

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
/tmp/quic-target/release/pinch64-quic-trial room /tmp/qin/history.z64 \
  /tmp/qin/history.script /tmp/qin/delay2.contract --work /tmp/qw \
  --fields 240 --delay 2 --seats 1/2/3/4 --topology routed --pace-hz 60
```

`--seats` gives each peer's ports, the first peer first, separated by `/`.
`--ipv6` makes the room listen on `[::1]` instead of `127.0.0.1`. A peer
that only connects stays on loopback when every link goes to loopback of
one family. Otherwise it binds any address, IPv6 when any of its links is
IPv6, so `peer` can link to another host. A peer that also listens connects
from its `--listen` address, so for a direct room across hosts give it a
routable or unspecified one, such as `0.0.0.0:0`.
`room` prints one JSON line. For a session it gives `matched`, the
one-link and two-link latency percentiles, and each peer's report: its
datagrams and bytes sent, datagrams dropped, received and rejected, stale
entries, stalls (requests that waited for an entry) and their time,
requests that started late for their pace, each link's ports and QUIC
round-trip estimate, setup time and emulation time. With
`--case guest-key`, `host-key`, `other-contract`, `other-delay` or
`port-overlap` the last peer is wrong in that way (in `host-key` it pins
a stranger in place of the first peer). `refused` is then true only when
every peer exits 1 before any field and reports no session. In
`other-delay` the faulty peer's contract also carries its own delay, so it
passes its local checks and another peer refuses it.

## Results

Host: 4-vCPU cloud container, Linux, IPv4 loopback, release build,
history guest (all four ports connected), 240 fields, delay 2 unless
given. The container has no IPv6.

### Two peers

The first slice (commit a99487af, then a `pair` command that `room
--seats 1/2,3,4` replaces) ran eight runs of each row, unpaced:

| Run | Delay | Ports | Faults | Matched |
| --- | --- | --- | --- | --- |
| d1 | 1 | 1 / 2,3,4 | none | 8 of 8 |
| d2 | 2 | 1 / 2,3,4 | none | 8 of 8 |
| d4 | 4 | 1 / 2,3,4 | none | 8 of 8 |
| split | 2 | 1,2 / 3,4 | none | 8 of 8 |
| drop10 | 2 | 1 / 2,3,4 | 10% dropped | 8 of 8 |
| drop30 | 2 | 1 / 2,3,4 | 30% dropped | 8 of 8 |
| drop50 | 2 | 1 / 2,3,4 | 50% dropped | 8 of 8 |
| reorder | 2 | 1 / 2,3,4 | reordered | 8 of 8 |
| drop30r | 2 | 1 / 2,3,4 | 30% dropped and reordered | 8 of 8 |
| noise | 2 | 1 / 2,3,4 | 10% dropped, guest noise | 8 of 8 |

A run counts as matched only when every peer exited 0, matched the plain
run at every field and completed every link. Before the finish described
above, the first version lost its last acknowledgements under loss: 4 of 8
runs at 50% loss ended with a peer unsure that the other held everything,
although every field matched. On this slice's code, one run each of
delays 1, 2 and 4, the 2/2 split, 50% loss, 30% loss with reordering and
noise matched again.

### Three and four peers

Paced at 60 Hz, three runs of each row. Seats were 1 / 2 / 3,4 for three
peers and 1 / 2 / 3 / 4 for four. One link: entries that crossed one
link; two links: entries the host relayed between two guests. Each cell
gives the range over the three runs.

| Topology | Peers | Faults | Matched | One link p50 / p95 ms | Two links p50 / p95 ms |
| --- | --- | --- | --- | --- | --- |
| routed | 3 | none | 3 of 3 | 0.1 / 1.3–3.3 | 0.2 / 4.4–5.0 |
| routed | 3 | 10% dropped | 3 of 3 | 0.1–0.2 / 6.4–6.5 | 0.2–0.3 / 6.9–8.6 |
| routed | 3 | 30% dropped | 3 of 3 | 0.2 / 13.2–13.8 | 5.3–5.9 / 16.7–16.8 |
| routed | 3 | 30% dropped, reordered | 3 of 3 | 6.2–6.3 / 17.6–18.1 | 12.5–12.6 / 29.5–29.9 |
| routed | 3 | 10% dropped, noise | 3 of 3 | 0.1 / 6.3–6.4 | 0.2 / 7.5–9.4 |
| direct | 3 | none | 3 of 3 | 0.1 / 2.0–3.1 | |
| direct | 3 | 10% dropped | 3 of 3 | 0.1 / 6.4–6.5 | |
| direct | 3 | 30% dropped | 3 of 3 | 0.1–0.2 / 13.0–15.5 | |
| direct | 3 | 30% dropped, reordered | 3 of 3 | 6.3–6.4 / 18.1–20.0 | |
| direct | 3 | 10% dropped, noise | 3 of 3 | 0.1 / 6.4–6.5 | |
| routed | 4 | none | 3 of 3 | 0.1–0.2 / 5.0–5.6 | 0.3–2.6 / 7.6–8.3 |
| routed | 4 | 10% dropped | 3 of 3 | 0.2 / 7.7–8.0 | 2.3–3.7 / 10.0–10.9 |
| routed | 4 | 30% dropped | 3 of 3 | 0.2–0.9 / 12.9–14.5 | 4.7–6.4 / 17.3–20.1 |
| routed | 4 | 30% dropped, reordered | 3 of 3 | 5.7–6.3 / 17.4–18.9 | 11.2–12.6 / 28.5–31.0 |
| routed | 4 | 10% dropped, noise | 3 of 3 | 0.2 / 6.3–8.6 | 1.6–4.0 / 9.8–11.3 |
| direct | 4 | none | 3 of 3 | 0.1 / 5.0–5.5 | |
| direct | 4 | 10% dropped | 3 of 3 | 0.1 / 7.8–8.1 | |
| direct | 4 | 30% dropped | 3 of 3 | 0.2 / 14.7–14.9 | |
| direct | 4 | 30% dropped, reordered | 3 of 3 | 6.4 / 21.2–22.2 | |
| direct | 4 | 10% dropped, noise | 3 of 3 | 0.1–0.2 / 7.6–8.4 | |

Traffic over 240 fields without faults:

| Topology | Peers | All peers sent | Host sent | Each guest sent |
| --- | --- | --- | --- | --- |
| routed | 3 | 107 KB, about 3,400 datagrams | 63–64 KB | up to 22 KB |
| routed | 4 | 176–186 KB, 5,500–5,800 datagrams | 116–125 KB | up to 20 KB |
| direct | 3 | 103–105 KB, about 4,300 datagrams | 32 KB (first peer) | up to 40 KB |
| direct | 4 | 176–177 KB, about 8,700 datagrams | 44 KB (first peer) | up to 44 KB |

- Every room matched the plain run at every field, 60 of 60 runs.
- Without faults, a relayed entry took 0.2 to 2.6 ms at the median, against
  0.1 to 0.2 ms over one link. With 30% loss its median was about 5 to 6 ms,
  because it can be lost on either link, against 0.2 to 0.9 ms over one
  link.
- A host sends each guest every other port, so its upload grows with the
  room: 116 to 125 KB over 4 s with four peers, about 250 kbit/s. A
  guest's upload stays near 20 KB whatever the room's size. In a direct
  room every peer's upload grows with the room. Per-port windows and
  acknowledgements make each datagram larger than one shared window would.
- The container runs four machines and their network threads on four
  vCPUs. In 3 of the 60 runs a peer started more than 100 of its 240
  requests late for 60 Hz, so the four-peer figures include CPU load.
- Setup took 7 to 42 ms per peer. Direct rooms took longer, because each
  peer links to the earlier ones in turn.
- With noise, the receivers rejected every malformed datagram (about 650
  per run in routed rooms, up to 2,000 in direct ones) and the rooms still
  matched.
- The first version of this slice sent one window for all of a link's
  ports, so a relay held each entry until it had every other port's entry
  of the same request. That added 3 to 4 ms to every entry the four-peer
  host sent, and its relayed median under 30% loss was 12 ms.

Every refusal case ended with every peer exiting 1 before any peer booted.
That held for two peers in the first slice and for four peers, host-routed
and direct, in this one, each case typically refused within a quarter of a second
(a refusing peer waits up to 1 s for its closes to drain).
The refusing peer gives the reason. In the room cases the first peer
refuses the faulty last peer, and every other peer is told "another peer
was refused" or that the link was lost. Peers still waiting to link when a
room fails are turned away.

In a direct room a fault between two later peers is not caught before
boot. With three direct peers, where peer 2 pinned a stranger in place of
peer 3, peer 1 had already answered both and booted. It then stopped when
its link to peer 2 closed. The driver's cases put the fault in the last
peer, which the first peer sees, so they do not show this. A host-routed
room has no links between guests, so its host decides the whole room.

| Case | Reason given |
| --- | --- |
| guest-key | The first peer rejects the client certificate: "the peer's certificate is not a pinned one". |
| host-key | The faulty peer rejects the first peer's server certificate with the same reason. |
| other-contract | "another CPU engine: here `cpu reference`, the peer `cpu native`" |
| other-delay | "another input timeline (prediction, or the input delay): here `timeline delay 2`, the peer `timeline delay 3`" and "another input delay: here 2, the peer 3" |
| port-overlap | "the peers must own the connected ports 1,2,3,4, each once" |

Each local check also refused its case before connecting, with exit 2: a
contract whose `timeline`, `program` or `ports` line disagrees with
`--delay`, the image or the script, and a script that unplugs a port in the
middle of the session.

The trial's own checks: `cargo test --release` (7 tests: the datagram
format, the entry store, the drop choice, ports, a room's coverage and the
hello check),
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

### IPv6 and Windows

Host: Windows 11 (build 26300) on an 8-core Ryzen 7 5700X, with WSL 3.0.5
(kernel 6.18) in mirrored networking mode. Release builds of
commit 5cb7d51b, the same history guest and contract, 240 fields, delay 2,
paced at 60 Hz, three runs of each row. Seats were 1 / 2 / 3,4 for three
peers and 1 / 2 / 3 / 4 for four.

IPv6 loopback in WSL (`room --ipv6`): all 48 rooms matched the plain run at
every field: three and four peers, host-routed and direct, with no faults,
10% loss, 30% loss with reordering, and 10% loss with noise. The median
latency over one link was 0.1 to 0.2 ms and over two links 0.2 to 0.4 ms,
as with IPv4 on the same host (24 of 24 rooms matched: the rows with no
faults and with 30% loss and reordering). Every refusal case
(the five above, four peers, both topologies) ended with every peer
refused before boot. A Windows build of the same commit matched over IPv4
loopback too, host-routed with four peers.

Between WSL and Windows, peers linked through the PC's LAN address,
192.168.1.3, with `peer` started outside `room` and listening on `0.0.0.0:0`: host-routed rooms with the host
in WSL and with the host in Windows, and direct rooms with three peers in
WSL and one in Windows. Every peer exited 0, completed every link and gave
the same field digests in all 6 rooms, including one with 30% loss and
reordering. QUIC's round-trip estimate was 0.3 to 0.4 ms on most links;
where one end ran on Windows, the other end's estimate was often about
3 ms instead. A Windows peer waited for an entry at nearly every request,
about 7 ms per request, but did not when every peer ran in Windows; the
cause is not known. The WSL clock is not the Windows clock, so one-way
latencies across the two are not reported.

IPv6 between WSL and Windows did not link at all, through `::1` or the
PC's global IPv6 address, in either direction: every handshake timed out.
The same global address worked between peers that all ran in WSL, or all
in Windows. WSL's mirrored mode reached Windows over IPv4 only on this PC,
so a cross-host IPv6 check needs a second machine.

These runs bound every connect-only peer to any address of its first
link's family. With the current rule (loopback for loopback links), on
commit 7fae907e, one
four-peer room of each topology over IPv4 and IPv6 loopback, an IPv6
`guest-key` refusal, a direct Windows loopback room, and one host-routed
and one direct room between WSL and Windows all matched again.

## Not covered

- IPv6 between two machines: WSL and Windows on one PC did not link over
  IPv6 (see above).
- Real networks between machines, firewalls, address changes and latency
  under a real network profile. On loopback a relay adds little; on a real
  network a relayed entry also crosses the host's path.
- A pin bound to a seat: any pinned peer may take any link. The trial
  also trusts its peers' acknowledgements: one that claims more than was
  sent would make the sender skip entries.
- More than one room per process, and late joiners.
- Rollback over the transport. The trial runs delay sessions only.
- Rendering, native engines, macOS and Android.
- Reconnection and session recovery (M6-05, #413).
- A contract from another build: apart from the `program`, `ports` and
  `timeline` lines, the trial trusts its own file as written, and it always
  runs from boot with the reference engines and no patches.
