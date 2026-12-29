# QUIC trial

This tool tries [Quinn 0.11.12](https://crates.io/crates/quinn/0.11.12)
(QUIC over rustls 0.23 with TLS 1.3) as the transport between two to four
Pinch64 processes. It holds the first two slices of M6-04 in
[#412](https://github.com/boburning/pinch64/issues/412): two peers, then
rooms of three and four, host-routed or directly linked. The result is
recorded in [Multiplayer](../../docs/MULTIPLAYER.md#quic-trial) and in the
[dependency candidates][candidates].

Like the [GGRS trial](../ggrs-trial/README.md), this historical tool has its
own Cargo workspace and lock file, outside product builds, audits, CI and
Renovate. No package ships it. See [dependency coverage](../../docs/DEPENDENCIES.md#automation-coverage)
for alerts on the trial lock.

The trial uses Quinn with `ring`. [Two-player rooms](../../docs/MULTIPLAYER.md#two-player-rooms)
later adopted Quinn with `aws-lc-rs` in
[`pinch64-room`](../../crates/pinch64-room/Cargo.toml).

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
  accepting peer requires a client certificate.
- **Seats.** Each pin is bound to the seat the room gave that peer
  (`--peer-pin PIN@PORTS`), as an invitation for one seat would carry it.
  A peer first checks its own invitation and stops with exit 2 when a key
  appears twice or two seats, its own included, share a port. The hello
  carries the connecting peer's ports and the seat it expects the
  accepting peer to hold. The accepting peer refuses, before it answers
  anyone, a hello whose ports are not exactly the seat of the key that
  sent it, a hello that expects another seat for itself, and a key that is
  already linked. The welcome carries the accepting peer's own seat, and
  the connecting peer checks it again. So a peer cannot take another
  peer's ports, even when the room would still own every port once, as
  long as a peer it links to holds the true invitation. The checks are of
  claims at setup: guests trust the host to relay entries, and in a
  host-routed room a guest's seats for the other guests go unchecked.
- **Local checks.** Before connecting, each peer checks that its own
  contract file describes the session it runs: the `program` line must
  match the image, the `ports` line the script's connected ports, and the
  `timeline` line `--delay`. A script whose connected ports change during
  the session is refused. The `core`, `host`, `renderer` and other lines
  are taken from the file as written, so the trial trusts that the file came
  from the same build.
- **Setup.** On one bidirectional stream per link, the connecting peer
  sends its ports, the seat it expects the accepting peer to hold, its
  input delay, its session length and its
  [session contract](../../docs/MULTIPLAYER.md#deterministic-session-contract)
  (written by `pinch64 cartridge rollback --delay --contract-out`). The
  accepting peer waits for every link it accepts, checks that the room's
  ports fit, then answers them all:
  `welcome`, with the ports it will send on that link, its own seat and a
  link epoch, or
  `refused`, with one reason per line. If one peer is refused, the others
  are told "another peer was refused". A host-routed host therefore checks
  the whole room before any peer boots. A direct room cannot promise that:
  a peer that has already been answered boots, and a link that fails later
  between two other peers ends its session instead (see below). The
  connecting peer checks that the welcome's own seat is the accepting
  key's seat, and that the welcome's ports include that seat and are not
  its own and not heard on another link. Last,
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
  for up to twice `--timeout-ms` (10 s by default). A peer resends on a link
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
- **Departure** (host-routed rooms). A guest given `--leave-at N` waits
  before request N until the host holds its entries, then closes its link
  with code 3 and exits 0. A guest given `--vanish-at N` exits there
  without closing, so the host finds it only by the idle timeout, which is
  `--timeout-ms`. A wait for an entry, and the wait at the end of a
  session, give up only after twice that. When a guest's link ends either
  way, the host records why (`left`, `lost` or the link's error) and the
  number of that guest's entries it holds, H. Request S = H + DELAY (under
  a raised delay, where H ends under the delay each request runs with) is
  the first that would need an entry the host does not have. As the owner
  chose, the room goes on: from S every peer runs that guest's ports at
  rest, connected with no button pressed and the stick centred. The host
  keeps relaying what it holds and sends each remaining guest
  `rest S ports P` on a new QUIC stream; a guest that rejoins later, or
  links to a standby guest that took over, is sent every switch again and
  ignores one it knows. It keeps each guest's link open until QUIC
  acknowledges every such stream's data, or the guest closes it complete.
  A peer that reaches S waits for that message, since it lacks the
  entries; one that ran request S without it fails, but a guest that
  resumed past S took the switch with the host's state. A standby guest
  that takes over does not wait for a seat it knows is at rest, ends one
  whose entries before its switch nobody holds any more, and a guest given
  a stop below a request it already ran fails. Every remaining peer then
  runs to the end, finishes its links for the entries the requests before
  S used of that seat and all of the others, exits 0 and reports `rests`.
  A host given `--end-on-leave` stops the room before S instead, as
  before: it sends `stop S`, and every remaining peer runs exactly the
  requests before S and reports `stopped_at`. A second departure gives the
  room a second switch, or with `--end-on-leave` can only lower S. After a
  seat is at rest the host agrees no pause. A leaving guest reports
  `complete` false if the host had not acknowledged its entries in time. A
  guest whose link to the host ends still fails, as does every peer of a
  direct room.
- **Pause** (host-routed rooms). A guest given `--pause-at N` asks the host,
  on a new QUIC stream before request N, for a pause of `--pause-ms`
  milliseconds (default 300); a host given it agrees one at once. A peer
  checks for a pause before each request. It passes the check for request
  `r` only after running request `r - 1`, which needs entry `r - 1 - DELAY`
  of every port outside its seat, and a guest gets those only from the
  host. For each seat, let `c` be the fewest entries the host holds of a
  port outside it: that seat's peer can be at most inside request
  `c + DELAY`. So the host picks P, the largest `c + DELAY + 1` over its own
  seat and each guest's seat, and no earlier than its own next check. It
  sends `pause P` to every guest. It drops a request while a pause is
  pending, after one has run, after a departure's stop, or when P would
  not be before `--fields`. From then until a guest answers that it
  has heard, the host sends it no entry from `P - 1 - DELAY` on. The guest
  may already hold such entries of other ports, but not of the port that
  set its `c`, so it cannot finish request `P - 1` before it knows of the
  pause, however late the message arrives. This holds after a stop too. A
  guest that gets a pause it has already passed fails. Each peer stops before request P
  and keeps serving its links, and a guest tells the host it is waiting.
  Once every remaining guest waits, the host waits the pause's length and
  sends `resume`. A guest that does not reach the pause within twice
  `--timeout-ms` fails the host. A departure's stop at or before P ends
  the wait without a resume. After the resume, each peer's pacing starts
  again from P. Each peer reports `paused_at` and `paused_ms`, and the host
  `resumed_us`. The host accepts only the control messages a guest sends,
  and a guest only those a host sends; another message closes the link
  with code 1.
- **Rejoin** (host-routed rooms). Every peer of a room is given the same
  `--rejoin-ms W`; only a relaying host or a guest with one link accepts
  it. When a guest drops its link (close code 4), its link closes without
  a code (as Quinn does for a dropped connection), its path is lost by the
  idle timeout or the link is reset, the host keeps its seat for W instead
  of stopping the room, unless a stop or pause is already agreed. A completed session, a leave, a failure (close
  codes 2, 3 and 1), this peer's own close, such as for a message the
  other peer may not send, and a protocol error still end the link for
  good. Meanwhile no peer can run past the guest's missing
  entries, and each waits up to W longer for an entry. A guest whose link
  ends that way links to the host again as at setup, retrying every
  100 ms until W has passed. The host takes links during the session
  only for this. It checks the hello as at setup, and the key must hold
  the seat that is waiting, within W of the link's end, with no stop or
  pause agreed. It answers with a new epoch and replaces the old link.
  Each link counts its connections, so events from the old connection
  are then ignored. Each side resends from what the other
  holds, and the session goes on. After W the host gives the seat up as
  a departure, for the cause it recorded, and refuses the guest. No pause
  is agreed while a seat waits. A guest given `--drop-at N` closes its
  link with code 4 before request N, waits `--drop-ms` and links again.
  The host reports each rejoin (`rejoined`: ports, held entries, time
  away, cause), and a guest reports how many times it linked again
  (`rejoins`). A lost path is found only after the idle timeout, and the
  guest's handshake may wait for the path to come back, so W must cover
  the outage past the idle timeout. The host's accept loop answers any
  number of handshakes, each for up to three times `--timeout-ms`; a
  product would bound it.
- **Resume** (host-routed rooms). A guest given `--resume` has lost its
  machine and links as a rejoining guest would, with ` fresh` after its
  hello's first line; the host refuses such a hello at setup. When the
  seat is waiting, the host takes its machine's state between two
  requests (`CartridgeSnapshot`, about 6.3 MB here) and answers with it,
  the request it runs next, and every entry of the guest's own ports that
  it holds. The guest refuses an answer that reaches past the session,
  and own entries that differ from its script, closing its link with
  code 1. It restores the state, keeps its own entries, makes the rest
  from its script up to that request and runs on from there. Only its
  first link is fresh: a later rejoin is a plain one. A
  guest given `--restart-at N` closes its link with code 4 before request
  N and exits, as a guest that crashed would. The host refuses a fresh
  guest once its own machine has ended. A resuming guest reads answers of
  up to 64 MiB.
- **Host loss** (host-routed rooms). A guest given `--standby ADDR`
  listens there from setup, prints `standby ADDR` and offers to stand by:
  its hello says ` standby ADDR`. Of the guests that offer, the host
  agrees the two on the lowest ports, first to last, and says so in its
  welcome, one entry per standby guest in that order. A standby guest's
  own entry is `standby you` and then, on a line each, every other
  guest's key pin and seat (`guest PIN PORTS`); any other standby guest's
  entry is `standby ADDR PIN PORTS`, its address, key pin and seat. A
  guest takes those keys into its TLS pins, so a room of invited
  guests, who pin only the host, can survive the host's loss too. A host
  takes an offer of an unspecified address (`0.0.0.0` or `::`) as one of
  the address the guest linked from (an IPv4-mapped one as IPv4). A
  guest refuses standby lines unless it has one link and none it accepts,
  a welcome that makes it a standby guest when it did not offer, one
  that names a guest on its own or the host's ports, one that names
  another key for a seat it pinned, or another seat for a key it pinned,
  and one with more than two standby guests, itself twice, a key or seat
  twice, or another standby guest missing from its own guest lines.
  A direct room's peer, and a host given `--rejoin-ms`, refuse a hello
  that offers, and a host refuses an offer whose address does not read.
  With no offer the room has no standby guest, as before. A host given
  `--leave-at N` waits until every guest holds its entries before request
  N, then closes its links with code 3; one given `--vanish-at N` goes
  silent. When a guest's link to the host ends this way (code 3, a drop,
  the idle timeout or a reset), the first agreed standby guest takes over
  and the others link to it, as at
  setup, with ` migrate A,B,C,D` after the hello's first line: how many
  entries of each port they hold. The standby guest accepts each
  remaining guest seat once, one after another, within `--timeout-ms`,
  with a new epoch, and refuses any other hello. It then relays every
  port, like a host. A guest sends it every port but the standby guest's
  own, so the guests pool what they hold of each seat that is gone: the
  host's, and that of a guest that does not link in time, which departs
  too. Each such seat's entries end at the most the standby guest or any
  linked guest holds of them; a peer that ran a request held the entry it
  needed. The standby guest stops the room where the first of them ends,
  plus the delay, as for a guest's departure. A guest that is refused
  fails at once; one that gets no answer keeps trying for twice
  `--timeout-ms`, as the standby guest may find the loss up to an idle
  timeout later, and then tries the second standby guest the same way.
  The second standby guest itself first tries the first one like any
  guest, and links to it if it answers; if not, it takes over in its
  place, accepting the remaining guests for twice `--timeout-ms`, as long
  as they try it, and gives up the first one's seat at once, as not
  linked. Each try's handshake ends with its window, so the guests and
  the second standby guest move on together; a try whose hello went out
  waits up to `--timeout-ms` more for the answer, as the standby guest may
  already count it as linked. A guest that
  linked reports which standby guest it linked to (`migrated.standby`,
  0 or 1). Only one takeover happens. A host lost during a pause
  makes the guests fail, as nobody would end the pause. So does a link to
  the standby guest that ends in any way but complete (`DONE`), since
  only that guest may hold some pooled entries. `--standby` does not mix
  with `--rejoin-ms` or `--leave-at`; with `--vanish-at` a standby guest
  can be lost with the host. Every other guest of the room follows the
  agreed standby guests, whatever its options; a
  follower with `--rollback` matched in review, with a room driver
  changed to pass it (the driver refuses `--rollback` with host loss).
  A setup or rejoin hello
  with ` migrate` is refused. The standby guest sends each guest
  only the entries past the counts it reported. A guest waits up to two
  times `--timeout-ms` for an entry, plus twice `--timeout-ms` for each
  agreed standby guest, so that it outlasts finding the loss and trying
  each standby guest. Its report's `standby` lists the agreed standby
  guests, first to last: `this peer`, or the address of another.
  A host given `--withhold PORTS@N` sends the guest on PORTS no entry from
  N on, so that guests hold different counts when the host is lost.
- **Invitations** (host-routed rooms). A host given `--issue PORTS[@MS]`
  for each guest seat needs no `--peer-pin` for those guests. Once it
  listens it prints one `invitation CODE` line per seat:
  `pinch64-invite/1/ADDR/PIN/HOST/SEAT/EXPIRY/SECRET`, with the address it
  bound, its key's pin and seat, the guest's seat, the expiry in
  milliseconds since 1970 (default 10 minutes from now) and a 128-bit
  secret from the TLS provider's random source. A guest given
  `--invite CODE` takes the host's address, the host's pin and seat and
  its own ports from it, and cannot also take `--connect`, `--peer-pin` or
  other ports. It pins the host's key as before and adds
  ` invite SECRET` to its hello, so the secret travels only inside the
  TLS session with the pinned host. Such a host accepts any client
  certificate in the handshake (TLS 1.3 still checks that the guest holds
  its key) and checks the hello as before. A key that holds no pinned
  seat must then show a secret that matches one of the host's
  invitations, unexpired, for exactly the ports in its hello, and not
  already bound to another key. The host binds the key to that seat for
  the rest of the room, so a guest that drops or restarts links again with
  its key alone. After setup the host's listener takes only the pinned and
  bound keys again; a link that was already queued with another key is
  refused at its hello, before the host would wait for its state. A malformed invitation is refused without being
  repeated, and no refusal or report holds a secret; the host's report
  counts the keys it bound (`invited`).
- **Injected latency.** A peer given `--latency-ms M` sends every UDP
  datagram M ms late, plus up to `--jitter-ms J` more chosen per datagram,
  through a Quinn `AsyncUdpSocket` that wraps the usual one. QUIC sees it
  like a longer path: its round-trip estimate, acknowledgements and resends
  include it. Datagrams keep their order, as behind a queue: one task sends
  them in turn, none before the one sent ahead of it (`--reorder` reorders
  entries separately). So datagrams sent close together, as in a session,
  wait nearer latency plus jitter than sparse setup traffic does, whose
  round trips the host chooses from. A first version drew every datagram's
  delay on its own and so reordered them; QUIC then counted up to hundreds
  of them lost on a link, and at 150 ms with 50 ms of jitter a guest's link
  timed out. Latency and jitter together are at most 500 ms, the most that
  was run; a peer waits that much longer at exit, so that its last datagrams
  still go out. Such a peer binds a plain socket, which is not dual-stack on
  IPv6.
- **Delay chosen at setup** (host-routed, paced rooms). Every peer given
  `--delay-auto MAX` states the range `--delay..MAX` in its hello in place
  of the delay, and the host refuses another range as it refuses another
  delay. Once every guest has said hello, the host takes each link's QUIC
  round-trip estimate and chooses the longest round trip in requests,
  rounded up, plus one, within the range. That covers how this trial
  starts: a guest starts its requests when its welcome arrives and the host
  once the welcome is acknowledged, so an entry reaches the peer that needs
  it about a round trip after that peer's clock made it. The welcome ends
  with ` delay D`, which a guest checks against its range. Every peer then
  runs with D, rewrites its contract's `timeline` line to it and states it
  as a fixed delay in later hellos, so rejoins and a host's loss keep it.
  The host reports the round trips (`delay_rtts_us`). A guest that
  restarts would state the range again, so `--delay-auto` does not mix
  with `--resume` or `--restart-at`.
- **Delay raised during a session.** A host given `--readapt N` with
  `--delay-auto` chooses the delay again from its links' round-trip
  estimates every N requests. When the choice is higher, it agrees a pause
  of no length at the first safe request P, as for `--pause-at`, and the
  `pause` message carries the new delay (`pause P delay D`). A guest takes
  only a raise within the range it offered. From P on every peer runs with
  the new delay. Requests P to P + new - old - 1 hold the last entry
  applied before P, as a held controller would: every entry already sent
  is used in order, none is skipped or replayed, and the last one before P
  is held. The delay is never lowered: a lower delay would have to skip or
  merge entries that were already scheduled. A room raises its delay once,
  at its one pause, so the host refuses `--readapt` with `--pause-at`. It
  also refuses it with `--rejoin-ms`, since the raised delay is not the
  one a rejoining guest's hello states, and with `--leave-at` and
  `--vanish-at`, since a pending pause does not survive a takeover. A stop
  after the raise ends where the held entries end under the delay each
  request runs with. Reports give the change (`delay_change`, `[P, D]`),
  and the host's the round trips it chose from (`readapt_rtts_us`).
  `--latency-change R:M` sets a peer's injected latency to M ms from
  request R (or from its first request, for a guest that resumes later),
  to show it.
- **Rollback.** A peer given `--rollback W` (1 to 60) does not wait for a
  remote port's entry. It runs each request on its pace with the entry it
  knows, or else a prediction: the port's last entry held in order, or
  rest before the first. Its machine keeps the state from before every
  request not yet confirmed. Before each request the peer looks for the
  first request run whose entry for some port has since arrived and
  differs from what it applied; it restores the state from before that
  request and runs it and every later one again with what it knows now.
  A request is confirmed once every port's entry has arrived and was the
  one applied; the machine then drops the states before it. A peer runs
  at most W requests past the confirmed ones and waits there. After its
  last request it waits until every request is confirmed, so its
  reported digests are all confirmed ones. A switch to rest or a stop is
  taken as long as it lands at or after the confirmed requests: a peer
  that ran past a switch to rest runs those requests again, and one that
  ran past a stop drops the requests after it, also when the stop arrives
  while the peer waits for confirmation. A pause is refused. `--delay`
  still applies, so
  `--delay 2 --rollback 8` predicts only what is later than two requests.
  The window is the peer's own choice and is not in the hello or the
  contract, since it does not change what the room computes. A peer that
  runs ahead refuses `--leave-at`, `--vanish-at`, `--pause-at`,
  `--rejoin-ms`, `--drop-at`, `--restart-at`, `--resume`, `--standby`,
  `--readapt` and `--end-on-leave`: it has no settled
  state to pause at, give to a guest or hand on, and a raised delay would
  skip entries it predicted from. Reports add `rollback`: the window, the confirmed
  requests, requests first run with a prediction, rollbacks, requests run
  again and their time, the deepest rollback, and waits at the window.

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

Run from the root of a disposable copy of
[`f4a2b022`](https://github.com/boburning/pinch64/tree/f4a2b022cf2eca7ba0d35ab7adee027daf82d2d6)
from [#1912](https://github.com/boburning/pinch64/pull/1912). The rollback
tests supply the history guest and script. The product binary at that
revision writes the matching version 3 contract with the same delay. The
shell example prints the directory to inspect and remove when finished.

```sh
(
  set -e
  trial=$(mktemp -d)
  echo "Trial files in $trial"
  GGRS_TRIAL_INPUTS="$trial" cargo test --locked -p pinch64-headless \
    --test cartridge_run writes_the_ggrs_trial_inputs -- --ignored
  cargo run --release --locked -p pinch64-headless -- cartridge rollback --fields 48 \
    --input "$trial/history.script" --late 2=2 --delay \
    --contract-out "$trial/delay2.contract" "$trial/history.z64"
  cargo run --release --locked --manifest-path tools/quic-trial/Cargo.toml -- \
    room "$trial/history.z64" "$trial/history.script" "$trial/delay2.contract" \
    --work "$trial/room" --fields 240 --delay 2 --seats 1/2/3/4 --topology routed --pace-hz 60
)
```

Expect `"matched":true` and `"matches_plain":true` for all four peers.

For a new experiment on a later revision, local dependencies and the
contract can change. In a separate copy, run `cargo metadata --format-version 1`
in `tools/quic-trial`. Review the lock diff and rerun
`cargo deny --config ../../deny.toml check`. Check the contract version and
record new results with their revision.

`--seats` gives each peer's ports, the first peer first, separated by `/`.
`--ipv6` makes the room listen on `[::1]` instead of `127.0.0.1`. A peer
that only connects stays on `127.0.0.1` when all its links are IPv4
loopback. It binds a dual-stack `[::]` when any link is IPv6 (Windows
refuses the dual-stack socket quinn makes on `[::1]`), and `0.0.0.0`
otherwise, so `peer` can link to another host. A peer that also listens connects
from its `--listen` address, so for a direct room across hosts give it a
routable or unspecified one, such as `0.0.0.0:0`.
`room` prints one JSON line. For a session it gives `matched`, the
one-link and two-link latency percentiles, and each peer's report: its
datagrams and bytes sent, datagrams dropped, received and rejected, stale
entries, stalls (requests that waited for an entry) and their time,
requests that started late for their pace, each link's ports and QUIC
round-trip estimate, setup time and emulation time. With
`--case guest-key`, `host-key`, `other-contract`, `other-delay`,
`port-overlap` or `seat-swap` the last peer is wrong in that way. In
`host-key` it pins a stranger in place of the first peer. In
`port-overlap` it claims the first peer's seat, and in `seat-swap` (three
or more peers) it and the peer before it each claim the other's seat. A
peer that claims another seat holds an invitation altered to agree with
its claim, so it passes its own checks. `refused` is then true only when
every peer exits 1 before any field and reports no session. In
`other-delay` the faulty peer's contract also carries its own delay, so it
passes its local checks and another peer refuses it. With
`--case guest-leaves` or `guest-vanishes` (host-routed only) the last
peer leaves or goes silent at request `--depart-at` (default `--fields` /
2). `matched` is then true only when every remaining peer reports the same
one switch to rest, for that peer's seat, and no stop, and every remaining
peer's digests match to the end a plain session that runs that seat's
ports at rest from the host's switch; a peer that left must match it up to
where it left. The host must also report exactly that peer's seat
departing, for the case's cause, with the switch equal to its held entries
plus the delay and no later than the departing request plus the delay. For
`guest-leaves` the switch must be exactly that, and the leaving peer must
report leaving there. With `--end-on-leave` the host gets it, and the
same must hold of one `stopped_at` in place of the switch, with no switch,
and digests up to the stop.
With `--case guest-pauses` or `host-pauses` (host-routed only) the last
peer, or the host, asks for a pause of `--pause-ms` (default 300) at
request `--fields` / 2. `matched` is then true only when every peer
matches the plain session to the end and reports the same `paused_at`, no
earlier than that request, every peer waited at least `--pause-ms`, and
every peer made its entries for `paused_at` after the host's
`resumed_us`. In every other case each peer must report no pause.
With `--case guest-drops` (host-routed only) every peer gets `--rejoin-ms`
(default 1000), and the last peer drops its link at request `--depart-at`
(default `--fields` / 2) and links again after `--drop-ms` (default a
third of the window). `matched` is then true only when every peer matches
the plain session to the end, nobody stops or departs, the host reports
exactly that seat rejoining after a drop, holding no more of its entries
than the drop request, that peer reports one rejoin, and no other peer
rejoins. With
`guest-drops-late` the default `--drop-ms` is the window plus 100 ms. The
dropped peer must fail to link again, refused or finding the room already
ended, and the rest must match as for `guest-vanishes`, with cause
`dropped`. The host's loss still stops the room, after the standby guest
takes over. With `guest-restarts` the last peer exits at `--depart-at`
instead, and the driver starts it again with `--resume` after
`--drop-ms`. `matched` is then true as for `guest-drops`, except that the
restarted peer is compared from the request it started at, which must be
after request 0 and no later than its exit plus the delay, its restored
state must match the plain session's before that request, the host's
rejoin must name that request, and the restarted peer reports no rejoin.
Latency leaves out the restarted peer's entries before its start, both
those it took with the state and those it made before it exited.
Every other peer must start at 0. In every other case nobody may rejoin.
With `host-leaves` and `host-vanishes` (host-routed only) every guest
offers to stand by, the host must agree the second and (with three or
more peers) third peers, whose seats have the lowest ports, in that
order, and the host leaves or
vanishes at `--depart-at`. Every peer that reports must name the agreed
standby guests in order: a standby guest itself as `this peer`, every
other one by its address. `standby-vanishes` (three or more peers) loses
the first standby guest with the host at `--depart-at`: the second one
must take over, report the first one's seat gone as not linked after the
host's, and every other guest must report its link to the second one.
Otherwise every guest that linked must report the first one. `matched` is then true only when
the remaining peers match
the plain session up to one shared stop, the standby guest reports the
host's ports gone for the case's reason, with held entries that give that
stop, nobody else reports a departure, the standby guest took over with
every other guest linked, and each of those reports its link to it. The
standby guest's held count for each seat it gave up must be what its
departure says, and no lower than what it or any linked guest reported.
A host that leaves must fix the stop at its leaving request plus the
delay. `host-vanishes-unevenly` (four peers) makes this hold where it
matters: the host withholds its entries from `--depart-at` - 3 on from the
standby guest and vanishes at `--depart-at`, and so does the last guest,
which does not offer. These cases also run with `--invited`; the host
then has no report when it vanished.
`--latency-ms` and `--jitter-ms` go to every peer, together up to 500
ms. With `--delay-auto MAX` (host-routed, paced, not with
`guest-restarts`) every peer gets the range
from `--delay`, and `matched` also needs every peer to report one delay
within it; the plain session and the stop checks use that delay. Each
peer's report counts its stalls and their time and its requests that
started late for their pace, which show what the delay costs.
`--latency-change R:M` goes to every peer too. `--readapt N` goes to the
host, with `--delay-auto`, in a case where no peer pauses or drops and
the host is not lost. A raise must then be within the range and above the
chosen delay, every peer must report it and have waited at its request
(except a peer that left or stopped before it), and the plain session and
the stop checks run with it.
`--rollback W` goes to every peer, with `ok` or a case refused at setup,
and without `--readapt` or `--end-on-leave`; the plain session is the same
one, since rollback changes when a peer runs a request, not what it runs.
With `--invited` (host-routed, with any case but a host's loss or the
pinned-key refusals) the host issues an invitation for each guest seat
and every guest links with its invitation instead of pins. `matched` then
also needs the host to report every guest's key bound. With
`--case invite-expired`, `invite-wrong`, `invite-reused` (three or more
peers) or `invite-forged` the last guest's invitation expired 1 ms after
it was made, has another last digit in its secret, is the first guest's,
or names a stranger's pin in place of the host's. `refused` is then true
only when every peer exits 1 before the session, the host (or, for
`invite-forged`, the guest) gives that reason, and no peer prints a
secret except the host as it gives its invitations (`leaked`). Every
other case must also leak no secret.
The standby guest must give up both seats, the last one as not linked,
each with more entries than it held itself, and the room stops where the
first of them ends. In every other case nobody may take over. Latency
counts links as the room was set up.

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

Seats were 1 / 2,3,4 for two peers, 1 / 2 / 3,4 for three and
1 / 2 / 3 / 4 for four.

| Case | Reason given |
| --- | --- |
| guest-key | The first peer rejects the client certificate: "the peer's certificate is not a pinned one". |
| host-key | The faulty peer rejects the first peer's server certificate with the same reason. |
| other-contract | "another CPU engine: here `cpu reference`, the peer `cpu native`" (contract 3; contract 4 has a `timing` line there instead, and the case changes that) |
| other-delay | "another input timeline (prediction, or the input delay): here `timeline delay 2`, the peer `timeline delay 3`" and "another input delay: here 2, the peer 3" |
| port-overlap | "the peer seats this peer on ports 4, not 1" (four peers; "ports 3,4" with three, "ports 2,3,4" with two) |
| seat-swap | "the peer's key holds ports 3, not 4" and "the peer's key holds ports 4, not 3" (four peers); "ports 2, not 3,4" and "ports 3,4, not 2" (three peers) |

Every case refused with two, three and four peers, host-routed and
direct (`seat-swap` with three and four): 34 of 34 rooms, every peer
exiting 1 before any peer booted. A guest whose invitation put the host's
key on another seat than the host and the other guests did was also
refused by the host before any peer booted. Without the binding a seat swap
would run, since the room still owns every port once. On the same code,
24 sessions (two, three and four peers, both topologies, no faults and 30%
loss with reordering, two runs each, paced at 60 Hz) matched.

Each local check also refused its case before connecting, with exit 2: a
contract whose `timeline`, `program` or `ports` line disagrees with
`--delay`, the image or the script, and a script that unplugs a port in the
middle of the session.

### Departure

Host-routed rooms of two, three and four peers (seats as above), 240
requests at 60 Hz with delay 2 and `--timeout-ms 2000`. The last guest left
or went silent at request 120. Each case ran with no faults and with 30%
loss and reordering, twice: 24 of 24 rooms matched. Every remaining peer
stopped at the same request, and every peer's digests matched the plain
session up to its stop.

- `guest-leaves` stopped at 122 every time, as the host held entries 0 to
  119. The longest wait on a remaining peer was 0 to 45 ms.
- `guest-vanishes` stopped at 122, or at 121 in two lossy rooms where the
  host held one entry fewer. The remaining peers waited about 2 s, which is
  the idle timeout.

Departures at the end also matched: three peers unpaced with
`--timeout-ms 1000` and `--depart-at 239`, three runs of each case, and
four peers paced with 30% loss and reordering, vanishing at 238. Each
stopped at 240. A build that delayed the stop message by 40 ms or 300 ms,
standing in for a lost stream packet, still matched; before the host
waited for the acknowledgement, a 40 ms delay failed a room (found in
review). Stream packets are not covered by the fault injection, which
drops datagrams only.

On the same code normal rooms of every size in both topologies, with and
without 30% loss, matched to the end, and the refusal cases were refused.
The driver refuses a departure case in a direct room.

### Pause

Host-routed rooms of two, three and four peers (seats as above), 240
requests at 60 Hz with delay 2 and `--timeout-ms 2000`. The last guest or
the host asked for a 300 ms pause at request 120. Each case ran with no
faults and with 30% loss and reordering, twice: 24 of 24 rooms matched the
plain session at every field. Every peer of a room paused before the same
request: 123 in every room without faults, and 122 or 123 under loss. Each
peer waited 300 to 322 ms. The longest wait for an entry was under 2 ms
without faults and 6 to 33 ms under loss.

Four-peer rooms with 30% loss and reordering also matched at delay 1 and
delay 2, paced and unpaced, three runs of each case: 24 of 24. On an
earlier commit of this change, a build that delayed each `pause` and
`heard` message by 40 ms or 300 ms matched in 16 of 16 such rooms of two
and four peers, and a build whose guests did not wait for the resume
failed all 4 of its rooms.

Review found that the first version picked P one request too early and sent
entries after the pause that could reach a guest before it: lossy rooms at
delay 1 failed, and so did a two-peer room with the `pause` message delayed
40 ms. A second review found that a departure whose stop was exactly P,
with a guest's `pause` still in flight, left that guest without the
withheld entries. A build that reproduces it (a guest leaves at request
121 after a 400 ms wait, the `pause` to another guest arrives 800 ms late)
failed before the fix. After it, every peer stopped at 123 and completed,
in 3 of 3 rooms, with no pause.

The number of requests that started more than 1 ms late for their pace
varies between runs, with or without a pause. In the final matrix each peer
had 2 to 16. On earlier commits of this change one peer in a room without
faults had 135, late by a few milliseconds both before and after the
pause, and in one lossy four-peer room every peer was late for 212 to 238
requests; three reruns of that case had 8 to 24. A room without faults or
a pause had one peer with 57, and lossy rooms without a pause had 9 to 48.
At delay 1, paced rooms under loss had up to 164. The peers share 4 vCPUs.

On the same code normal rooms of every size in both topologies matched,
the refusal cases were refused, and a lossy departure of each kind
matched. The driver refuses a pausing case in a direct room.

### Rejoin

Host-routed rooms of two, three and four peers (seats as above), 240
requests at 60 Hz with delay 2, `--timeout-ms 2000` and `--rejoin-ms 1000`.
The last guest dropped its link at request 120. Each case ran with no
faults and with 30% loss and reordering, twice: 24 of 24 rooms matched.

- `guest-drops`: the guest linked again after its 333 ms away, and every
  peer matched the plain session at all 240 fields. The host held 119 or
  120 of its entries when the link ended and kept the seat for 336 to
  340 ms. The other peers waited about 270 to 355 ms for its entries.
  Pacing does not catch up on the gap, so 40 to 238 requests per peer
  started late.
- `guest-drops-late`: after the window the host stopped the room at 122,
  and the remaining peers matched up to there. The dropped guest tried
  100 ms after the window. In these runs the room had already ended, so
  its handshake timed out or got no answer. A build in which the host
  served its links for 2 s more showed the refusal path: the host
  answered that the seat was not waiting, in rooms of two and four peers.

Drops near the edges also matched, three peers with 30% loss and
reordering: at requests 1 and 239 in both cases, and at 3 and 238 on the
first version of this change. The late cases stopped at 3 (5 for a drop
at 3) and 240. Four-peer rooms at delay 1, unpaced and lossy, matched in
both cases, and a guest that dropped with `--drop-ms 0` was back after
about 3 ms.

Review found that the first version kept the seat of a guest that the
host had closed for a message only the host may send, so it could have
come back, and that it let a rejoin in after the window. A build whose
guest sends such a message now fails at once with the host's reason.
In review, a guest whose UDP path was blackholed for 2.2 s with
`--timeout-ms 2000` rejoined with `--rejoin-ms 3000` (cause `lost`) and
every peer matched; with 1000 it failed twice and rejoined once, at the
edge of the window.

On the same code normal rooms of every size in both topologies, departures
and pauses matched, and the refusal cases were refused. The driver refuses
a dropping case in a direct room.

### Resume

The same rooms as for rejoin, with `--case guest-restarts`: the last guest
exited before request 120 and was started again 333 ms later with
`--resume`. With no faults and with 30% loss and reordering, twice each,
12 of 12 rooms matched: every peer matched the plain session to the end,
the restarted guest from the request it started at. The host kept the
seat for 432 to 472 ms and sent about 6.35 MB of state. The guest's setup,
state included, took 34 to 53 ms, and it started at request 122, or 121
when the host held only 119 of its entries. The other peers waited up to
about 480 ms.

Restarts at requests 1, 2 and 3 (started at 3, 4 and 5) and at 238 and
239 (started at 240) matched, and so did unpaced lossy four-peer rooms at
delay 1 and delay 0. At 240 the restarted guest runs no request, so only
its restored state is compared. A build that skipped the restore failed
at its restored state, for restarts at 120 and 239.

Review found that a resumed guest that later dropped linked again as a
fresh guest and was sent the state again, that the guest did not check
the answer's bounds before using them, that a restart at the end showed
nothing about the state, and that the room's latency counted the
restarted guest's missing production times. The restarted guest now
reports its restored state's digest. With 30% loss and reordering,
restarts at 1, 120 and 239 then matched, with a one-link latency p95 of
18 to 20 ms. A resumed guest that dropped again at 180 came
back as a plain rejoin.

On the same code normal rooms, refusals, departures, pauses, drops and late
drops matched as before.

### Host loss

Host-routed rooms of two, three and four peers (seats as above), 240
requests at 60 Hz with delay 2 and `--timeout-ms 2000`. The host left or
vanished at request 120. Each case ran with no faults and with 30% loss
and reordering, twice: 24 of 24 rooms matched on the final code (and 48 of
48 on two earlier builds). Every remaining peer stopped at 122 (121 once,
when the guests held only 119 of the host's entries), with matching state.
A standby guest alone in a two-peer room stopped by itself. The new links
were up 0 to 18 ms after a guest found the loss. A host that leaves is
found at once; one that vanishes only by the idle timeout, so the guests
waited about 2 s for its entries.

`host-vanishes-unevenly` (four peers) matched in 8 of 8 rooms on the
final code: with no faults and with 30% loss and reordering, three times
each, and at `--depart-at` 3 and 239. The standby guest held 117 entries
of the host's and the last guest's ports, the remaining guest 119 or 120,
and the room stopped at 121 or 122 from the pooled counts (4 or 5, and
240, at the edges). A first version that withheld from `--depart-at` - 2
matched in every run, review included, with a margin of one entry under
loss. The standby guest waited the full `--timeout-ms` for the vanished guest. Builds that
gave up the vanished guest's seat, or every seat, at what the standby
guest held itself stopped at 120 while the remaining guest ran past it,
and failed. The plain `host-vanishes` case does not tell those builds
apart, since every guest usually holds the same counts.

Departures at requests 1 and 239, with 30% loss and reordering, stopped
at 3 and 240 and matched, and so did unpaced lossy four-peer rooms at
delay 1 (stop 121) and delay 0 (stop 120). At 239 the other guest held
one entry fewer than the standby guest and took it from there.

Builds with faults: a guest that claimed the standby guest's seat, or
sent a hello without ` migrate`, was refused and failed at once with the
reason; the other peers went on. A guest that did not link at all, or
only after the standby guest's wait, left its seat to depart. The rest
stopped together. The late guest's handshake got no answer, because the
standby guest had already finished. A host that agreed a pause and then
vanished made both guests fail within 4 s.

Review found that the first version pooled only the host's entries, so a
guest that did not link could leave another guest past the stop; that a
host lost during a pause left the guests waiting for ever; that the cases
could not tell pooling from no pooling; and that a guest gave up while
the standby guest might still be finding the loss. A second round found
that a guest that left after the takeover was given up over every pooled
port; guests that stand by or follow can no longer leave, and a link lost
after the takeover fails the room. A guest that exited just after linking,
in a separate build, left the others to finish when its link was already
complete.

On the same code normal rooms of every size in both topologies, the
refusal cases, guest departures, pauses, drops, late drops and restarts
matched as before. The driver refuses a host's loss in a direct room.

The trial's own checks: `cargo test --release` (19 tests: the datagram
format and its rejections, the entry store, the drop choice, ports,
seats, a room's coverage, the agreed stop with the control messages and
which link ends allow a rejoin, the hello check, a fresh hello, the
state in a resuming guest's answer and its bounds, a migrating
hello, an invitation's format, binding and refusals, an invited
hello, the chosen delay with its stated range, and a raised delay's
entries and stops, with its entries against a held controller's),
`cargo clippy --release --all-targets` and `cargo fmt --check`.

At the time of this trial, `cargo deny --config ../../deny.toml check`
(cargo-deny 0.22.3) found no advisories. It reported four license errors
under the policy then in force for `ring` 0.17.14 (Apache-2.0 AND ISC),
`rustls-webpki` 0.103.17 (ISC), `untrusted` 0.9.0 (ISC) and `subtle` 2.6.1
(BSD-3-Clause). All four are compatible with GPL-3.0-or-later. rustls
0.23.49 deprecates its `ring` provider because it has no post-quantum key
exchange. The trial uses it anyway, to keep the C and assembly build small.
Its default `aws-lc-rs` provider would bring `aws-lc-sys` 0.48.0 (ISC,
Apache-2.0, MIT and BSD-3-Clause terms). Build costs on each target were
an open question. [#1878](https://github.com/boburning/pinch64/pull/1878)
later added scoped license exceptions for the product room dependencies.

### Agreed standby

The standby guest is agreed at setup rather than named on each guest's
command line. With every guest offering, host-routed rooms of two, three
and four peers (seats `1/2,3,4`, `1/2,3/4` and `1/2/3/4`) ran `host-leaves`
and `host-vanishes` pinned and invited, the four-peer `host-vanishes` also
with 30% loss and reordering, and `host-vanishes-unevenly`. On the final
build 32 of 32 rooms matched in two rounds. On an earlier build four
invited rooms whose host vanished failed only the driver's invitation
check, which read the first report as the host's. Every peer that
reported named the
second peer, the standby guest on the lowest port, and the stops were
those of the named standby before. Invited rooms, which could not survive
the host's loss before, now do: their guests linked to the standby guest
with the keys from the welcome. (Rooms of three and four peers now agree
two standby guests; see the next section.)

A build whose standby guest did not take the other guests' keys still
matched pinned rooms, where every guest pins every key, but its invited
guests could not link to it. A build whose host agreed the offer on the
highest port made the driver report no match, pinned and invited. Unit
tests check the offer in every hello, the welcome's lines both ways, an
unspecified offered address, and each refusal of a guest. The
regression rooms, drops, restarts, the earlier host-loss cases and 38
invitation rooms matched or were refused as before on the final build; a
host-loss room with
`--invited`, refused before, now matches.

### Second standby

A room of three or four peers now agrees two standby guests, so that it
survives losing the first one with the host. With every guest offering,
`standby-vanishes` ran in rooms of three and four peers (seats
`1/2/3/4`, `1/2,3/4` and `1/2/3,4`), pinned and invited, and the
four-peer room also with 30% loss and reordering: 16 of 16 rooms matched
in two rounds. The third peer took over in each. Both it and the other
guests spent twice `--timeout-ms` on the first standby guest after
finding the host's loss; the other guests then linked to it at once,
about 4.1 s after finding it, and its takeover ended there too, as it
does not wait for the first standby guest's seat. The longest stall was
about 6.1 s, against the 12 s a guest waits with two standby guests.
Rooms stopped at request 122, the vanishing request plus the delay, as
when only the host is lost, or one or two earlier with loss. An earlier
build whose second standby guest also waited out its window for the
first one's seat ended its takeovers at about 8.1 s, with stalls of
about 10.1 s. In the three-peer rooms the second standby guest took over
alone. The 16 host-loss rooms of the previous section matched again,
each guest of three- and four-peer rooms naming both standby guests in
order, and the second one linking to the first as a guest. A build whose
guests tried only the first standby guest failed every
`standby-vanishes` room and still matched the others; a build whose
second standby guest took over without trying the first failed
`host-leaves` and `host-vanishes` too, as the room split. No room makes
the second standby guest or the guests find the host's loss late, so its
longer window under such skew, and a first standby guest that is alive
but slow, are not tested. Unit tests check the host's choice of the two
lowest offers, each guest's lines with one or two standby guests, and
the refusal of lines that name a key or seat twice or leave the other
standby guest out of a standby guest's. The regression rooms, drops,
restarts, the earlier host-loss cases and 38 invitation rooms matched or
were refused as before.

### Invitations

Host-routed rooms of two, three and four peers (seats as above), 240
requests at 60 Hz with delay 2 and `--timeout-ms 2000`, with `--invited`:
each room ran clean and with 30% loss and reordering, and with a guest that
left, vanished, paused, made the host pause, dropped and rejoined, dropped
past the window and restarted: nine cases at three sizes, run twice, 54 of
54 rooms matched, with every guest's key bound, and 27 of 27 again after the
review's fixes, and the refusal cases as below. The rejoining and restarted
guests linked again with their bound key, and the late guest was refused as
before.

`invite-expired`, `invite-wrong` and `invite-forged` at each size and
`invite-reused` at three and four peers were refused before the session,
each for its reason, with no secret printed. In `invite-reused` either
guest may be refused, whichever links second. In `invite-forged` the
guest refuses the host's certificate, so the host sees a failed handshake.
A build whose host took any secret ran the expired, wrong and reused
cases and failed them (`invite-reused` was refused only because two
guests claimed one seat, without the reason). A build that repeated the
shown secret in its refusal was reported as `leaked` and failed in the
expired case, and after review also in the wrong-secret case, whose
altered secret the driver now checks too.

On the same code normal rooms of every size in both topologies, the
pinned-key refusal cases, guest departures, pauses, drops, late drops,
restarts and host loss matched as before, clean and with 30% loss and
reordering. The driver refuses `--invited` in a direct room, with a
host's loss or with a pinned-key refusal case. IPv6 was not run: the
container has no IPv6 loopback.

### Latency and the chosen delay

Host-routed rooms of two, three and four peers (seats as above), 240
requests at 60 Hz, `--timeout-ms 2000`, with every peer sending 10, 25 or 50
ms late, each run four times: at a fixed delay of 2, and with
`--delay-auto 30` from 2 with no other fault and with 10% loss; and twice
with jitter of half the latency. The four runs are two rounds, on the first
and the second of the sockets described below, which do the same without
jitter; the jitter column is the second round only. The table counts rooms
that kept pace: no peer started more than half its requests late. At no
latency a room starts 10 to 40 requests late while it settles.

| Latency | Fixed 2 | Chosen | Chosen, 10% loss | Chosen, jitter |
| --- | --- | --- | --- | --- |
| 10 ms (chose 3) | 10 of 12 | 12 of 12 | 10 of 12 | 5 of 6 |
| 25 ms (chose 5, 6 once with jitter) | 0 of 12 | 11 of 12 | 11 of 12 | 6 of 6 |
| 50 ms (chose 8, 10 with jitter) | 0 of 12 | 10 of 12 | 11 of 12 | 6 of 6 |

All 180 rooms over three rounds matched the plain session at
the delay they ran, so the choice costs only time. At a fixed delay of 2
every peer of a 25 or 50 ms room was late for every request, and waited
1.3 to 6.8 s for entries in a 4 s session; with the chosen delay most
peers waited no more than 50 ms in all. The QUIC round-trip estimates at
setup were about 24, 54 and 104 ms.

A room that falls behind does not catch up: every peer then waits for
the others' late entries, so the pace never returns; some rooms are
behind from the start. That is what the misses are. They came at every
latency and size of three or four, with and without loss, and also at a
fixed delay of 2 at 10 ms. The samples are small and the miss rate
varies between runs: in the review, three peers at 25 ms missed twice in
a row and then kept pace four times, and four peers at 25 ms with 12 ms
of jitter kept pace in only 4 of 9 rooms, against 6 of 6 here. A fixed
delay of 7 missed 1 of 3 of those too, so the 4-vCPU host, where four
processes run their machines and pacing at once, is part of the cause,
but one request of margin often does not cover jitter for four peers.

A first rule took half the round trip of the longest path through the
host. It chose 3 for two peers 25 ms apart, and the guest then waited for
the host's entries at almost every request: the host starts its requests
a round trip after a guest that it welcomes, so its entries arrive a
round trip after the guest's own clock made them. A fixed-delay sweep
agreed: two peers 50 ms apart kept pace from delay 7 (the rule chooses 8)
and not at 5; four peers from 8 and not at 7.

Three sockets were run: a first that drew each datagram's delay on its
own, a second that chained the due times so that they never decrease,
and the final one, which also sends the datagrams from one task. The
jitter column is from the second. On the final one, nine jittered rooms
(2 to 4 peers, 10 to 50 ms, run beside other rooms) all kept pace, with
no datagram counted lost. On the first, which reordered datagrams,
jitter of half the latency left 7 of 18 rooms behind (most at 25 and
50 ms with three or four peers), with up to about 70 datagrams a link
counted lost, while the other columns were as above (one earlier round,
72 rooms).

Under the chosen delay, with 25 ms of latency and four peers, clean and with
30% loss and reordering, a guest leaving, vanishing, pausing, making the
host pause, dropping and rejoining or dropping too late, the host leaving or
vanishing, and the uneven host loss all matched (18 of 18 rooms on the first
and on the second socket, and 17 of 18 on the final one), as did an invited
room. The miss was the uneven host loss with loss and reordering, run beside
other rooms: the remaining guest held no more of the vanished guest's seat
than the standby guest (117), so the case could not show pooling; the state
matched, and three reruns passed. Every peer ran the chosen delay of 5, and
each stop was the held entries plus 5. Three peers at 20 Hz with a guest
leaving matched at 150 ms with 50 ms of jitter (three times; twice the first
socket lost a guest there), at 450 ms with 50 ms (chose 21) and at 500 ms. A
peer with another range (`3..30` against `2..30`) was refused before the
session. The driver refuses `--delay-auto` for a direct room and for
`guest-restarts`.

On the same code, rooms without latency, the refusal cases, departures,
drops, restarts, host loss and invitations matched as before.

### A delay raised during the session

Host-routed rooms of two and four peers (seats `1/2,3,4` and `1/2/3/4`),
240 requests at 60 Hz, `--delay-auto 30` from 2, five rooms of each row in
one round. With `--readapt 30`, latency rising from 10 to 50 ms at request
60 made the host raise the delay from 3 to 8 at request 91 to 94, with
round trips of about 102 ms. Rooms that kept pace (no peer late for more
than half its requests):

| Room | Two peers | Four peers |
| --- | --- | --- |
| 10 then 50 ms, raised | 5 of 5 | 2 of 5 |
| 10 then 50 ms, not raised | 0 of 5 | 0 of 5 |
| 50 then 5 ms (chose 8, kept) | 5 of 5 | 4 of 5 |
| 25 ms (chose 5, kept) | 5 of 5 | 4 of 5 |

This is one round of five rooms a row, and the miss rate varies between
runs as above. All 40 rooms matched the plain session with the delays
each ran. Without the raise the guest of a two-peer room started 185 to
192 of 240 requests late and stalled 174 to 182 times. With it, the
guest started 34 to 47 late, from the roughly 30 requests between the
latency change and the raise. In four reruns of that room the guest was
47 to 95 late, and once the host was late for 126 requests, which misses
the rule above. The pause starts every peer's pacing again at the
resume, so lateness from before it does not carry over: the four-peer
rooms that missed fell behind after the raise, stalling again, in one
room about 170 times a peer. Why is not established. Delay 8 at 60 Hz
leaves about two requests of margin over a 102 ms round trip, and four
machines share 4 vCPUs. The misses in the other rows are the four-peer
margin problem described above. Three earlier rounds ran a
version that replayed older entries after a raise and also lowered the
delay from 8 to 2 when latency fell. They matched too, but a lowered delay
skipped five entries already sent and a replay applies a press twice, so
the raise now holds the last entry and lowering was taken out.

Six case configurations matched in each of the two sizes. Five had latency
rising and the delay raised: a guest leaving at request 120, one vanishing
at 120, one leaving at 96 (after the raise at 91 to 94), one vanishing at
92, and an invited room. In the sixth a guest left at 101 while latency
fell, with no raise. The stops were the held entries plus the delay at
that point, and a guest that vanished before the pause left the room
stopped before it. The pinned-key, other-delay and port-overlap refusals
were refused as before, and the driver refused `--readapt` without
`--delay-auto` and with a pause, a drop or a host's loss. On the same code
the regression rooms, departures, drops, restarts, host loss and
invitations matched as before.

### Neutral controls after a departure

The owner chose that a room goes on when a guest leaves, with that seat's
ports at rest. Host-routed rooms of two, three and four peers (seats
`1/2,3,4`, `1/2,3/4` and `1/2/3/4`), 240 requests at 60 Hz, delay 2,
`--timeout-ms 2000`, with the last guest leaving, vanishing or dropping
past its rejoin window. On the final build 44 of 44 rooms matched:

- 23 rooms went on with the seat at rest. Each remaining peer reported
  the one switch, ran all 240 requests and matched the plain session with
  that switch: at request 120 (switch at 121 or 122), with no faults and
  with 30% loss and reordering; at request 3 (switch 5); at 239 (switch
  240, the end); and with invitations.
- 9 rooms with `--end-on-leave` stopped at 122, as before.
- 12 rooms under a raised delay (`--readapt`, latency rising from 10 to
  50 ms), in two and four peers, with guests leaving and vanishing before
  and after the raise, switched at the held entries plus the delay each
  request ran with.

A first build failed every four-peer room whose guest left at 239: with
the switch at the session's end, the host still waited for every entry of
the seat to finish its links. On the build after that fix, 27 more rooms
leaving or vanishing at 238 and 239, with and without `--end-on-leave`,
matched. A guest that came back after its window was refused, since its
seat was no longer waiting. Making the peers keep the last held entry in
place of rest, or the host switch one request early, made the driver
report no match (in review). On the final build the regression rooms,
drops, restarts, host loss and invitations matched as before.

Review found that a guest that rejoined or resumed after a switch failed,
since it was told the switch again, and that after the host's loss the
standby guest waited for a seat at rest and stopped the room below where
peers had run. With both fixed, a separate build whose driver let another
guest leave at request 40 ran a guest dropping and rejoining, a guest
restarting, a second guest leaving, and (with the peer's check relaxed)
the host leaving or vanishing afterwards: every remaining peer took both
changes, ran to the same request and matched the plain session with them.
The room driver's own checks do not cover two departures.

### Rollback over the transport

Host-routed rooms of two and four peers (seats `1/2,3,4` and `1/2/3/4`),
240 requests at 60 Hz, `--timeout-ms 2000`, two rounds. Each round ran four
modes, delay 2, delay 4, `--delay 0 --rollback 8` and `--delay 2
--rollback 8`, under five profiles: no faults, 15 ms and 30 ms each way,
30 ms with up to 10 ms jitter, and 5% loss. All 80 rooms matched the plain
session at every request. A room kept pace here when no peer started more
than 60 of its 240 requests late:

| Mode | Two peers | Four peers |
| --- | --- | --- |
| delay 2 | 6 of 10 | 3 of 10 |
| delay 4 | 7 of 10 | 6 of 10 |
| delay 0, rollback 8 | 0 of 10 | 0 of 10 |
| delay 2, rollback 8 | 0 of 10 | 0 of 10 |

No rollback room kept pace. A request took the machine thread about 11 ms
on this 4-vCPU container, the trial's hash of the whole state included,
out of a 16.7 ms field, which leaves little room for running requests
again. Even two-peer rooms at delay 2 with no faults, which made at most
one rollback, started 70 to 162 requests late. There a request took 13 to
15 ms against 11 to 12 ms in the delay rooms, but delay 0 rollback rooms,
which also keep a state per request, took 11 to 13 ms on their first
runs, and the time to drop kept states is not counted. Why those rooms
fell behind is not established: capture, drop and restore were not timed
apart here (the [rollback reference](../../docs/MULTIPLAYER.md#measure-rollback-before-optimizing)
timed them for a retail game). Each rollback runs requests again at the
cost of a request. At delay 0 a peer
made 54 to 60 rollbacks and ran 72 to 208 requests again on average per
profile in two-peer rooms, and 83 to 113 rollbacks and 113 to 385
requests in four-peer rooms; no rollback went deeper than the window of
8. Once behind, a peer's pace does not catch up, so these counts measure
cost, not added latency: in the matrix a rollback peer waited at most
about 0.3 s at its window (later two-peer rooms at 30 ms with jitter
waited up to about 0.9 s there), and its wait for confirmation after its
last request is not reported, while four-peer delay 2 rooms with jitter waited about
4.4 s in all per peer.

Making the machine skip its restore made a two-peer room at 30 ms report
no match. Predicting rest in place of the last entry still matched, with
more rollbacks (74 against 64 in one room). Every case refused at setup
was still refused with `--rollback 8`. Unit tests check the kept states'
keys, the search for the first wrong request and the requests to run
again, and the confirmed frontier, one against a toy machine over 200
random arrival orders; running again from one request too late, or
keeping or dropping one state too many, fails them.

This agrees with the [rollback reference](../../docs/MULTIPLAYER.md#measure-rollback-before-optimizing):
rollback needs a request well under the field's time, and cheaper kept
states, to run ahead. Whether it does on a real GPU host remains
owner-only evidence; on this container delay mode with a delay that covers
the round trip is the profile that keeps pace.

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
then in the trial (`guest-key`, `host-key`, `other-contract`, `other-delay`
and `port-overlap`, four peers, both topologies) ended with every peer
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
link's family. The current rule, rerun after seat-bound pins landed, on
the commit that records this paragraph: in WSL, 16 of 16 rooms matched
(three and four peers, both topologies, IPv4 and IPv6 loopback, no faults
and 30% loss with reordering), and all 12 refusal cases with `--ipv6`
(`seat-swap` included, both topologies) refused before boot. On Windows,
four-peer rooms of both topologies matched over IPv4 and IPv6 loopback.
Between WSL and Windows over IPv4, two host-routed rooms (the host on
either side) and one direct room completed with the same digests in
every peer. Binding `[::1]` on Windows had failed with WSAEINVAL, which
is why an IPv6 link now binds `[::]`.

## Not covered

- IPv6 between two machines: WSL and Windows on one PC did not link over
  IPv6 (see above).
- Real networks between machines, firewalls, address changes and latency
  under a real network profile. On loopback a relay adds little; on a real
  network a relayed entry also crosses the host's path.
- Changing seats during a session.
- Two peers that both swap seats agree with each other, so a two-peer
  room cannot see the swap.
- The trial trusts its peers' acknowledgements: one that claims more than
  was sent would make the sender skip entries.
- More than one room per process, and late joiners.
- Rollback over the transport beyond the cases above: with a pause, a
  rejoin, a restart, a departure on purpose or the host's loss, with a
  window agreed in the hello, with peers that mix delay and rollback, and
  with a cheaper kept state than a whole `CartridgeSnapshot` per request.
  A product would keep the confirmed state for a guest that links again.
- Rendering, native engines, macOS and Android.
- A resumed guest's own entries come from its script, as a replay
  would; a product would take them from the host or start that seat
  idle. No room had a save or a Pak, and the state is sent
  whole and unchecked over the reliable stream. A
  silent loss, two seats down at once, and a rejoin combined with a pause
  or a departure were run only in review, with separate builds. A link
  that closed without a code and a direct room were not run. The window
  is configured on every peer, not agreed in the hello. A rejoin from another address is
  only a new connection from the same socket here. A rejoin does not
  cover the host: with `--rejoin-ms`, a guest whose link to the host ends
  still drops and retries.
- A departure in a direct room.
- After a host's loss the room stops; it does not go on with neutral
  controls on the host's ports. A guest's departure combined with a pause
  was not run; departures with a rejoin, a restart or a host's loss were
  run only with a separate build. If the host is lost while its switch to
  rest is on the way, a standby guest that did not get it waits for that
  seat and stops the room, and a guest that got it and ran past fails. The
  host agrees the offering guest on the lowest port at setup, without
  weighing the guests' links or checking that its address is reachable
  from every guest (an unspecified address becomes the one the guest
  linked from, which behind a NAT is not one the others can reach); and
  the room's state, saves and Paks stay with each peer. If both standby
  guests are lost too (or the only one, in a room of two), or the host is
  lost during a pause, the guests fail. A late guest usually
  finds the room already ended. If only the standby guest's own link to
  the host fails, it takes over alone and stops while the host goes on
  with the others. A guest that links and then stalls holds up the guests
  after it until the standby guest's wait ends.
- A second standby guest that cannot reach a first one that is still
  alive, but whose own link to the host ended, takes over as well: the
  room splits in two, each half giving up the other's seats and stopping
  where its pooled entries end. A first standby guest that finds the loss
  more than about `--timeout-ms` after the others leaves the guests trying
  the second one, so the same can happen. Rooms of more than two standby
  guests.
- Saving the stopped session's progress.
- Lowering the delay during a session, which must skip or merge entries
  already sent, or take a catch-up pacing; more than one raise, or a raise
  with a rejoin, a departure of the host or a pause; a pacing that lets a
  room catch up once behind; jitter measured before the choice; a
  restarted guest under a chosen delay; and real network paths,
  asymmetric links and latency on IPv6. A raise only follows QUIC's
  smoothed round trips, checked every N requests, so the room stalls
  between a rise in latency and the raise.
- Short human-entered codes, which need a rendezvous service with
  server-side rate limits, and a way to share an invitation. Here the
  host prints its invitations and the room driver passes them on the
  command line, where other local users can read it. An invitation
  cannot be revoked while the host runs, and a guest can use it only at
  setup, not to join a running room. Any refused hello at setup, a
  missing or wrong secret included, ends the room for everyone, as an
  unpinned key did before; after setup the host takes only pinned and
  bound keys again. Invitations name the host's bound address, so a host that
  listens on an unspecified address gives one that no guest can reach.
  The host trusts its own clock for expiry. Direct rooms still need every
  key pinned.
- A pause in a direct room (a peer there that asks for one has its link
  closed), a second pause, a pause while a guest departs (tested with a
  separate build only), and a pause the
  players end rather than one of a fixed length. Control streams are not
  covered by the fault injection; delayed `pause` and `heard` messages
  were tested with a separate build only.
- A contract from another build: apart from the `program`, `ports` and
  `timeline` lines, the trial trusts its own file as written, and it always
  runs from boot with the reference engines and no patches.
