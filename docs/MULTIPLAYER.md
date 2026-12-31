# Multiplayer delivery

[D24](DECISIONS.md#d24-delivery-boundaries) defines the
delivery boundary. [The audit](MULTIPLAYER_RESEARCH.md) records the inspected
revision, upstream comparisons and unresolved choices. [Qualification](TESTING.md#multiplayer-qualification)
defines the evidence needed for claims. Issues and [Project #3](https://github.com/users/boburning/projects/3)
own live status.

## Delivery order

| Stage | Deliverable and owner |
| --- | --- |
| Existing machine work | M2-04/M2-06 preserve guest-timed port observations, pending events, saves and checkpoints for covered hardware. M3-03 covers native execution and restore equivalence. M3-05 covers GPU visibility and restoration. Extend these contracts when their implementation reaches the affected state. |
| Local release | M4-02 owns modeled controller/accessory behavior at the player boundary and host assignment. M4-03 owns durable progress and recovery. M4-09 integrates the accessible standalone journey, M4-06 owns the libretro adapter, and M4-05 owns Android. M5 verifies the declared release envelope. |
| Frontend online qualification | M4-06 can qualify RetroArch or another supported frontend as soon as the relevant restore, input and hardware paths work. Publish support only for observed frontend/build/device modes. First beta still requires the existing local/serialization gates and can ship before online qualification. |
| Standalone online workstream in M6 | [M6-03](https://github.com/boburning/pinch64/issues/411) qualifies deterministic delay and rollback in independent instances. [M6-04](https://github.com/boburning/pinch64/issues/412) delivers LAN/direct play with bounded session operations. [M6-05](https://github.com/boburning/pinch64/issues/413) evaluates and qualifies optional internet rendezvous, relay and recovery. Cross-platform support is scoped at each stage. |
| Advanced and preservation work | M6-05 records dispositions for spectators, late join, sharing, host migration and public matchmaking. [M6-06](https://github.com/boburning/pinch64/issues/414) evaluates original communications as part of hardware expansion. |

### Local player experience

Treat a **physical input source** as a host device or keyboard layout, a
**local player** as a seat with an optional profile, a **participant** as a
device/process admitted to an online session, and a **guest port** as one of
the console's four Joybus ports. A participant may supply several local players,
and a player may use several local input sources or two guest ports for games
that read two controllers. Port occupancy, attached accessories and analog and
digital values are guest-observable. UI labels, native device handles, profile
metadata and participant identities stay outside canonical state. Avoid adding
a universal input abstraction before the existing adapters need the boundary.

Use a sensible first-controller or keyboard default, then allow other players
to join by pressing a button or choosing a device. Show named seats, input
activity, assigned ports, accessory state and absent devices. Preserve explicit
assignments over auto-discovery, avoid stealing an occupied seat, and allow
reassignment, clearing and a controller/keyboard mix. Test independent sticks
and buttons in simultaneous two-, three- and four-player play. Include stick
range, dead zones, direction, C-buttons, independent rumble stop/routing and
per-player/global defaults with per-game overrides where useful. Support true
dual-controller layouts with explicit labels. Avoid presenting a device's
transient enumeration index as a persistent identity.

Distinguish physical-source correction, such as resting-center drift and
measured travel, from logical player/profile or guest-port choices, such as
bindings and preferred response. Physical correction follows a confirmed input
source across supported reassignment; logical choices retain their declared
scope. Show which scope a setting changes and reset that scope independently.
An ambiguous reconnect cannot silently select another device's calibration.
Keep source correction, player/port assignment and Pak ownership independent.

Preserve existing port-scoped tuning and its effective behavior when adding
device calibration. Current per-port records do not identify the physical
device that produced them; do not infer that association from the attached pad
or enumeration order. Migration must not reinterpret those records or apply
the same correction again under another scope. Record the resulting guest
input for deterministic playback; replay does not apply current host
calibration or response settings again.

Use persistent platform identifiers where available, with runtime instance IDs
to distinguish identical connected devices. If reconnection identity is
ambiguous, offer a short identify-by-press interaction within the reserved
seat; do not silently exchange players or Paks. Neutralize released controls
and stop rumble on removal. Model an explicit unplug or Pak swap only at a
supported guest boundary; a brief Bluetooth dropout need not change the
emulated topology. Assign a Pak to a chosen profile/slot and keep bytes across
physical reconnects. Refuse conflicting writable ownership of the same Pak.

Qualify modern USB/Bluetooth controllers and documented N64 adapters with
negative cases for missing axes, unsupported rumble, raw accessory access and
identical devices. Raw adapters that expose physical accessories need an
explicit checkpoint/persistence contract before use in speculative modes.
Use the Android input APIs' device lifecycle, source types, descriptor and
per-device key/motion events, while tolerating reused IDs, suspend and original
adapter limitations. Exercise handheld built-in/external combinations, docked
reassignment, Steam Input remapping/virtual duplicates, and controller-only UI.
Provide keyboard navigation, visible focus, text scaling, labels that work
without color, and clear actions for missing devices. Android and Steam Deck
claims require their native evidence under the existing host scope.
[SDL gamepad API](https://wiki.libsdl.org/SDL3/CategoryGamepad) ·
[Android controller input](https://developer.android.com/develop/ui/views/touch-and-input/game-controllers/controller-input) ·
[Steam Input](https://partner.steamgames.com/doc/features/steam_controller)

## Deterministic session contract

1. Negotiate an exact build/protocol/state contract initially. Compare canonical
   normalized cartridge digest, region and startup/boot path, hardware and
   expansion memory, controller/accessory topology, applied content patch
   identity, reset rules and deterministic options, initial cartridge/Pak
   digests, the requested timing profile and the accepted engine/renderer
   and host-equivalence envelope.
   Use the [resolved hardware contract](ARCHITECTURE.md#automatic-hardware-configuration).
   Compare the effective boot hardware and initialized media state, including
   mounted identities and relevant writable contents for supported devices.
   Peers may use different catalog versions or host haptic routes when effective
   hardware, accepted behavior and input contracts agree. Keep topology fixed
   online until every affected transition can be ordered, agreed and replayed
   with compatible media and independently verified effects.
   Exchange no ROM or firmware. Reject incompatibilities before boot with
   a player-facing explanation. The headless
   [rollback reference](TESTING.md#rollback-reference) writes and compares
   a first exact contract of this kind (`pinch64_host::session`). Qualify broader cross-version or cross-host
   interoperability through evidence and explicit compatibility rules.
2. Assign stable guest simulation intervals and agreed per-port input entries.
   Start by testing completed guest VI-field boundaries, tracking before/after
   ordering, interlace and PAL/NTSC, distinct from presented frames and game
   update cadence. Hold each sampled port value for the agreed interval, using
   the existing guest SI/PIF transaction to latch its input at the qualified
   request boundary. Polls straddling an interval, multiple polls in a field,
   rescheduled/disabled VI and no-field exits need fixtures. If a fixed field
   boundary cannot complete reliably or introduces material latency, evaluate
   explicit guest-tick intervals or bounded sub-field changes. Packet arrival,
   vsync, frontend clocks and host input timestamps can govern admission/pacing
   but never change an already assigned guest sample or a guest device clock.
3. The external session chooses which input timeline to run, using confirmed
   input only for delay mode and bounded repeat-last values initially for
   prediction. A different authoritative entry triggers restore immediately
   before the first changed interval and ordered replay to the frontier. Define
   acknowledgment across all active port owners before advancing the confirmed
   frontier, account for controls with deterministic ordering, and halt
   prediction beyond the accepted depth. A single local step and a rollback
   step execute the same machine and ordered effects.
4. Only comparable confirmed boundaries exchange versioned canonical hashes.
   Fix byte order, field order and representations (including floating-point
   bits, integer clocks and sorted keys). Hash actual guest state and pending
   effects independent of serializer allocation, pointers, caches of host code,
   driver handles, presentation history, and optional diagnostics. Keep
   per-subsystem digests and a bounded guest-boundary trace/confirmed input
   log to narrow first divergence by replay. Hashes detect differences and
   provide no protection from cheating by a peer.
5. On a mismatch, stop speculative progress and save publication. Keep original
   diagnostics local and offer deliberate redacted export. Initial recovery is
   restart from the agreed baseline or end safely. A later one-shot resync may
   use a validated checkpoint from the agreed source plus confirmed inputs,
   require every active peer to verify identity/hash and resume at the same
   boundary, and retain recovery copies. Bound attempts, bytes and time.
   Repeated divergence or incompatible schemas abort. Never accept arbitrary
   peer state into a normal offline profile.

### Checkpoint and renderer coverage

A complete checkpoint covers CPU/COP0/COP1/TLB, instruction and data caches,
registers/exception and delay state, RSP scalar/vector state/DMEM/IMEM,
RDRAM, native framebuffer and hidden coverage/depth, RDP command/TMEM/tile
and raster state, VI/AI, MI/PI/SI/SP and other modeled interrupt/device
state, PIF/Joybus and latched inputs, cartridge hardware/save protocol,
accessory state, guest clocks and all pending events, work, buffers, and
interrupt ordering needed for the continuation. Immutable cartridge bytes
are identified by digest and resolved locally. RTC (when supported), random
seeds, and other external observations must be canonical inputs or excluded
with an explicit support restriction. Reuse existing state ownership and
versioned formats as applicable. In-memory checkpoints, public durable save
states, replay files and untrusted network imports have distinct lifetimes and
validation requirements. Host metadata needed to resume presentation or
delivery belongs in its own scoped record.

At the initial eligible guest boundary, explicitly complete and publish GPU
effects using the existing visibility rules, capture canonical renderer-owned
state, and restore transactionally. Pending guest operations beyond the chosen
GPU completion boundary still survive in the snapshot. Exercise both imported
RDRAM and mirrored buffers, cache/DMA overlap, feedback/readback, hidden
buffer writes, persistent TMEM and tile state, partial command submission and
full-sync interrupts. Recreate or invalidate resources and compiled/derived
state as needed, with fences and ownership preventing stale GPU work from
writing to a restored memory generation. Do not save Vulkan handles or assume
replaying from a blank renderer reproduces subsequent frames. Compare
selective replay from a known renderer checkpoint only if the necessary
commands, versions and effects can be bounded and reproduced. If exact
continuation cannot be provided for a path, leave that path unqualified.

Suppress redundant host presentation and delivery during replay only.
Rendering operations that write guest-visible memory, influence later draws or
produce completion/interrupts still run. Preserve the documented visual
continuation where expected, including separate enhancement history and
VI field history. Compare actual output beyond a restore and exercise
old-generation DMA/GPU work as a negative control. Qualified native or
interpreted catch-up can use the same guest contract. Losing compiled artifacts
may cost time but may not change continuation. AOT preparatory caches and
alternate runtime exports inherit no multiplayer guarantee.

### Measure rollback before optimizing

Start with a reusable buffer and bounded ring of full checkpoints, then
measure capture, restore, resimulation and GPU waits independently at native
resolution. For scale, a 10 MiB complete checkpoint at 60 fields/s copies
600 MiB/s in one direction, and 12 such states retain 120 MiB before working
buffers. Measure actual sizes, percentiles, dirty fraction, allocations, memory
bandwidth, extra GPU work, and headroom for a multi-interval correction on the
supported floor. Compare latency, stall frequency, effective delay and memory
against the same delay-only session under identical network traces. Ready a
delay-only supported profile if correct rollback exceeds its resource budget.

The headless [rollback reference](TESTING.md#rollback-reference) gives a
first full-checkpoint baseline: a new checkpoint before every request in the
window, restore and replay to the frontier, checked against the plain
confirmed run. It does not reuse checkpoint buffers yet or separate GPU
waits and memory peaks. Most of each restore was the renderer rebuild
zero-filling about 56 MiB of new renderer scratch buffers. Reusing the retired
processor's buffers cut the restore p50 on one private retail run on lavapipe
from 36 ms to 9 ms, with identical traces.
The reference also publishes audio and the save only once a request and
every earlier one are confirmed, and the same holds for Rumble Pak motor
changes and Controller Pak bytes. Each port's card is written only to that
port's own file. An interrupted session can write its last published state
with its contract, and a later session that agrees with the contract
resumes from it and ends where an uninterrupted run does.

With `--delay` the same reference runs as a delay-only session instead. On
the same private retail run (1,200 rendered fields, port 1 four requests
late, lavapipe on a 4-vCPU cloud host, one run each), the plain run took
43.5 s, delay 41.5 s with 4 requests of input lag on every port, and
rollback 60.8 s with no local lag. Delay runs a different, delayed input
history, so its time is not lower overhead. Rollback's 84 rollbacks replayed
335 requests (replay p50 40 ms, longest correction 4 requests), and 1,451
checkpoints took 1.0 ms each at p50. A misprediction adds one restore and up
to four replays, about 170 ms on this host, to a request that otherwise
takes about 33 ms. This is one title and a fixed lateness on a software
renderer, not a network trace or a supported-floor device.

With more ports late, rollback cost follows how often late ports' inputs
change and how late they arrive. On one private four-player title (900
requests of its boot, title and menu screens, rendered on lavapipe on a
4-vCPU cloud host, release build, one run each), port 1 was local and ports
2 to 4 changed every 3, 5 and 2 requests, a fixed synthetic rate rather
than a recorded play session:

| Ports | Lateness | Rollback wall | Rollbacks | Replayed | Delay wall |
| --- | --- | --- | --- | --- | --- |
| 2 | port 2: 4 | 57.0 s | 300 | 1,199 | 22.5 s |
| 3 | ports 2-3: 4 each | 73.3 s | 420 | 1,679 | 21.2 s |
| 4 | ports 2/3/4: 2/3/4 | 86.6 s | 660 | 2,308 | 22.3 s (D = 4, row 4's run) |
| 4 | ports 2-4: 4 each | 91.9 s | 658 | 2,632 | 22.3 s |

Plain runs of the same scripts took 22.2 to 24.0 s. Every rollback session
was complete and reported the plain run's traces and audio. Per operation
the costs did not grow with more ports: first-execution p50 12 to 16 ms,
replay p50 15 to 17 ms, restore p50 7.7 to 8.6 ms and capture p50 1.0 to
1.2 ms, with the longest correction 4 requests. Peak RSS was 334 to 340 MiB
against 273 to 279 MiB for delay. At p50 costs the longest correction (one
restore and four replays) takes about 69 to 77 ms on this host, longer
than four 60 Hz fields (67 ms), and about 190 to 210 ms at p95 costs. Even the
plain run is slower than real time here, so this host shows only relative
cost: real-time headroom needs a supported-floor device with a hardware
GPU.

On a hardware GPU the same four-player title is bound by emulation, not
rendering. On an AMD RX 9070 XT under Windows (1,800 rendered fields, port
2 four requests late, so 600 rollbacks replay 2,399 requests), a plain run
took 26.8 s. Of that, RDP publication and scanout took about 2 s, and the
rest was the CPU and RSP. A first execution or a replay cost about 12 ms at
p50 and a restore about 4 ms.
Rollback took about 72 s when it waited for every
replayed picture. Waiting for none saved about 0.5 ms per replay and about
4% of the wall time. Real
time for this script would need replays of about 2.5 ms, so the remaining
lever is faster emulation, not rendering. Fewer mispredictions also help:
the script changes a late port every three requests, more often than real
play.

Evaluate reuse before dirty pages/deltas or copy-on-write. Dirty tracking must
include CPU, cache writeback, DMA, mirrored/imported GPU and hidden writes;
full restore and a hardware-derived workload provide a correctness control.
Measure chain depth, rebasing, memory peaks and tail cost. Copy-on-write adds
write barriers and host/FFI portability costs, and may conflict with imported
RDRAM. Evaluate compression first for bounded transfers, disk or cold history,
with bounded decoding. Keep hot-path compression conditional on measured tail
benefit. Share deterministic restore, input logs and output isolation with
diagnostic replay, debugging, rewind, runahead and recovery as needed, while
giving each consumer its own retention, persistence and side-effect rules.
No rewind implementation is a prerequisite for rollback.

### GGRS trial

The [GGRS trial](../tools/ggrs-trial/README.md) (Dec 2026, GGRS 0.13.0) ran
two peers in one process through GGRS over an in-memory transport. It
compared every field's machine state with a plain run of the confirmed
script. All 17 layouts matched on the history guest. They covered latency,
stalls at the prediction limit, sparse saving, input delay, sync-test, and
one peer owning several ports. When one peer was made to diverge, both
peers reported desyncs. The GGRS schedule and the cost of each operation
were close to the rollback reference, with about the same number of
advances, saves and loads. The largest cost was the desync checksum. GGRS
asks for one at every save, and encoding and hashing the full 6 MB snapshot
took 5 to 11 ms per save.

**Decision: defer adoption.** GGRS adds what the reference does not have:
a peer protocol with a synchronization handshake, input exchange,
frame-advantage time sync, checksum reports and spectators. Revisit it when
standalone rooms need a peer protocol. It does not replace the reference,
which stays the control for correctness and effect publication. Adoption
then needs:

- a cheap checksum instead of a full-state hash
- policy entries for the unmaintained `instant` and `bincode` 1 and for
  `instant`'s BSD-3-Clause license, or an upstream release without them
- our own answer to disconnects, because GGRS gives a disconnected endpoint
  default input for good and cannot rejoin it
- the checks the trial did not run: real sockets and loss, rendered and
  retail guests, and changes to input delay during a session

## Progress and external effects

| Concern | Standalone default and qualification policy |
| --- | --- |
| Initial progress | Default to the session progress of the host's last game together, which starts fresh, or explicitly choose a fresh start or an owner-supplied copy. Before start, show which cartridge save and per-port Paks are being shared with participants. Confirm the snapshot manifest/digests. Sync validated, bounded images to session-local copies. Keep originals recoverable. |
| Ownership and keeping progress | A designated local owner may export the confirmed cartridge progress. Each Pak has a named owner who may export their confirmed Pak separately. Others can keep a separate copy when the owner explicitly enables it. Use explicit destinations, backups, and existing durable-write policy. Never silently overwrite a participant's existing save or merge two branches of bytes. |
| Speculation and interruption | The guest performs save operations normally in speculative state, including busy deadlines and reads of its own writes. Hold durable writes and output intents outside speculative state. Release eligible writes once from the confirmed branch, recover from a committed versioned session copy after crash/disconnect, and stop publication across an unresolved divergence. Where an online export is allowed, preserve the last agreed state and require explicit promotion outside the session. |
| Audio, presentation and rumble | Re-execute guest AI and accessory behavior. For initially qualified online audio, buffer to a confirmed watermark where acceptable. If measured latency warrants early audible output, use a separate monotonic delivery frontier with deduplication and a bounded correction/fade policy. Never double-submit replayed PCM. Route rumble only to the owning local seat and deduplicate or deliver on confirmation. Clear pending host effects on abort/reset. |
| Achievements and cheats | Disable standalone achievement submission and hardcore claims in initial online modes. A later integration needs explicit provider rules and confirmed, deduplicated events with account consent. Runtime cheats are the host's, act for everybody, are named in the contract and are told to every player. A supported pre-applied ROM patch must have identical negotiated identity and explicit consent. Treat modified content separately in qualification. |
| State slots, rewind, runahead and controls | Disable manual state loads, rewind, runahead and unilateral fast-forward/reset during standalone online play. Initially leave manual save states unavailable in online play. Schedule pause/resume and reset for an agreed boundary with acknowledgments and epoch changes where appropriate. Keep approved replay/export distinct from hotkeys. Ordinary offline controls remain available where independently qualified. |

Check the loaded effective guest configuration and its integrity policy
before disclosing any player media. An automatic recommendation, selected
revision or unavailable effect cannot change the admitted session. Keep
seat identity independent of save ownership and confirm consent for assisted
network exposure. If discovery or traversal is denied or unavailable,
retain an actionable direct or local path where supported.

## Libretro qualification path

Use the frontend's established input-frame synchronization. The core owns four
emulated ports, per-port descriptors/device choices including disconnected
ports, deterministic callbacks and a complete serializable state. The
frontend owns routing, lobby, transport/relay, input delay, pacing, save-file
policy, and user controls. Avoid the core netpacket interface for this route.
Qualify standard callbacks before considering any optional frontend-specific
extension.

M4-06 qualifies the effective frontend/core analog-conditioning policy for
ordinary local play as well as online claims. Callback axes may already include
frontend calibration, dead zones or response changes; the core cannot assume
raw device values or discover that processing automatically. Keep frontend
configuration authoritative. When the frontend supplies drift correction,
provide and qualify a route with no additional core drift dead zone, retaining
the separately declared conversion to N64 range and gate. Document supported
frontend settings and any core-owned choice, including their effective
sequence. Do not import standalone device profiles or require a new ABI.

Use the pinned ABI header and the supported frontend's actual calls. Test
poll/get-state ordering, device selection, digital and analog range, rumble
interface lifetime, region/timing and reset, including hosted/local mixed
players and unsupported device outcomes. Provide an honest maximum
serialization size while content is loaded, bounded encode/decode, deterministic
padding/bytes, and atomic rejection for invalid versions, lengths, media and
schema. Test stable buffers, repeated serialize/restore including after
resource recreation, and no ABI pointer reuse beyond lifetime. Record any
serialization quirks truthfully. The reviewed RetroArch source has a
32 MiB automatic lockstep threshold and consults core-info
capabilities. Qualify actual rollback or lockstep for the shipped frontend
revision, core-info metadata and content, including the selected scanout and
hardware context. State size alone establishes neither performance nor mode.
[RetroArch selection](https://github.com/libretro/RetroArch/blob/06b66c23d923f86e7220675f49bbd88b58dbc0bb/network/netplay/netplay_frontend.c#L8298-L8313)

Standard input sync is a distinct trust envelope from standalone. The
reviewed RetroArch code can warn and continue on a different core version or
content CRC, log a failed state load and keep running, or disable state CRC
checks after an initial mismatch. The adapter must atomically reject invalid
state; qualification must also check what the session and frontend do next.
Document which admission, disconnect and recovery guarantees the actual
frontend provides. Require a supported preflight or a clearly scoped workflow
where the frontend cannot enforce a required check. Withhold that mode if its
required safety behaviors cannot be demonstrated.
[Handshake and failure handling](https://github.com/libretro/RetroArch/blob/06b66c23d923f86e7220675f49bbd88b58dbc0bb/network/netplay/netplay_frontend.c)

Before hosting, use a sanitized session-specific save envelope by default.
If sharing a populated envelope is supported, require deliberate consent to
the data included. The reviewed RetroArch sync path sends the whole
`RETRO_MEMORY_SAVE_RAM` buffer to the joining peer. A preserved chip region
or unassigned Pak can contain unrelated progress even when disabled for this
game. Never use ordinary profiles as the default online setup. Separately
verify host-to-client disclosure and preservation of both parties' on-disk
progress. Test the frontend's save-path fallback when it cannot create an
isolated session directory. [RetroArch save sync](https://github.com/libretro/RetroArch/blob/06b66c23d923f86e7220675f49bbd88b58dbc0bb/network/netplay/netplay_frontend.c#L1540-L1649) ·
[Current save envelope](../crates/pinch64-libretro/src/save.rs)

Validate real frontend save/restore behavior with cartridge save RAM and all supported Paks,
including startup import, netplay initial-state sync, autosave, client unload,
disconnect and subsequent offline launch. Keep frontend-owned stable save
memory separate from speculative writes as the ABI permits. A core observes
callbacks and AV-enable flags but cannot infer an authoritative confirmation
frontier from them. Avoid independent file writes and never treat skipped A/V
or a fast-state hint as permission to skip guest work or commit speculative
progress. Qualify the frontend's isolation and publication behavior with
disposable paths before recommending persistent online progress. If a frontend
cannot safely keep progress for a mode, restrict the qualified workflow to
isolated/disposable save paths as applicable, or withhold the mode if reliable
isolation is unavailable. Verify audio, rumble and achievements jointly with
the frontend. Test current interim software-frame delivery and negotiated
Vulkan as distinct paths, including GPU readbacks and context loss. A fake
frontend or an ABI smoke test cannot establish a netplay claim.

## Standalone rooms and networking

Deliver the offline deterministic harness and delay baseline first, then LAN
discovery and direct invitations with authentication. Start with a small
session host coordinating player/port claims, settings, compatible inputs and
controls. Every gameplay participant runs the same machine locally. Compare
authenticated host-routed input with direct peer links as topology choices
using four players. Host routing simplifies confirmation/control and NAT
testing and can add a hop and a failure point. A mesh can reduce hops but has
up to six links for four devices and more interruption and confirmation cases.
A relay forwards encrypted traffic when direct connectivity fails. A server
running guest simulation introduces compute, hosting and a different trust
model. It is outside the initial workstream.

The first standalone deliverable has two to four players, up to four total
ports including mixed local/remote seats, host/join, visible ready/seat
assignment, direct endpoint entry as a fallback, and player-readable content,
save, connectivity and performance errors. Scope LAN discovery to a private
local network while a player explicitly searches or hosts, and provide manual
join for multicast isolation or permission denial. Test IPv4 and IPv6 on
applicable platforms, including firewall prompts and network-change behavior.
Keep plain transport and debug endpoints local to test environments.

For internet convenience, evaluate account-free private rooms with short
human-entered codes and shareable invitations, explicit expiry and revocation,
bounded lookup attempts, and authenticated encrypted transport. Short codes
need server-side rate limits and must not be the only bearer credential or
identity mechanism. Bind the invite/session and peer identity to transport
authentication, recheck per-port ownership, and keep rendezvous credentials
out of logs. Prefer reusable well-maintained encrypted protocols and
libraries. Accept direct connection failure under some NATs and firewalls
without traversal or a relay; offer a clear fallback and self-hosted
rendezvous/relay. Test mixed IPv4/IPv6, carrier-grade and restrictive NAT,
UDP-blocked fallback, signaller outages, and permission/port constraints.
Offline play and plain LAN/direct use no public service.

Limit packet sizes, history, peers, queues, resend windows, snapshots,
bootstrap deadlines, decompress/parse work and transfer rates. Authenticate
before accepting gameplay data or allocating meaningful session resources.
Reject stale epochs, duplicates, out-of-range ports, unauthorized role
changes and invalid payloads. Separate timely input traffic from ordered
control/snapshot transfers so a large restore cannot block fresh input. Use
synthetic protocol tests for bounded rejection and recovery. Keep credentials,
private endpoints, invite links, ROM contents and save bytes out of routine
logs. Direct P2P generally reveals endpoint addresses; signaling, STUN and
relay operators see connection metadata, and chosen peers necessarily see
the save data supplied to the session. Document endpoint choices, log
retention and what relay operators can observe. No telemetry uploads; let
players choose and review any diagnostic export.

Separate operation of a low-traffic signaller from carrying gameplay over a
relay. Record expected egress, success rate, TURN credential rotation, abuse
mitigation, upgrades, service downtime and operator ownership before any hosted
commitment. For illustration, six bidirectional four-player mesh links relayed
at 20 kbit/s each way would use roughly 108 MB/hour of relay egress before
protocol overhead and snapshot transfers. Measure actual byte rates/relay
ratios and who pays. Initial release planning authorizes no paid capacity,
default third-party endpoints or mandatory internet services.

### QUIC trial

The [QUIC trial](../tools/quic-trial/README.md) carries a delay session
between two Pinch64 processes with Quinn 0.11.12. It is the first M6-04
transport slice. Each peer pins the other's self-signed certificate, and
TLS 1.3 authenticates both sides. Each peer first checks that its own
contract file matches its image, ports and delay. Before either peer boots,
the guest sends its ports, its delay, its session length and its session
contract on a reliable stream. The host welcomes it with a session epoch or
refuses it with the differences. Inputs then travel as datagrams. Each
datagram carries up to 32 unacknowledged entries and the sender's
acknowledgement, so a lost datagram is covered by the next one.

On IPv4 loopback in a 4-vCPU cloud container, with the history guest over
240 fields, both peers matched a plain run of the same delayed script at
every field and finished holding each other's entries, in 8 of 8 runs of
each case. That held at delays 1, 2 and 4, with ports split one to three
and two to two, with 10, 30 and 50% of datagrams dropped, with reordering,
and with malformed datagrams that the receiver rejected. Setup took 5 to 11
ms. With 50% loss the longest wait for an entry was 48 to 166 ms per run. A
wrong key on either side, another contract, another delay, and overlapping
ports were each refused before either peer booted, and the refusing peer
gave the reason. The first version lost its final acknowledgements under
heavy loss; the trial now closes cleanly only when both peers hold every
entry.

Decision then: continue with Quinn for the standalone transport, without
adopting it into the product workspace. [Two-player rooms](#two-player-rooms)
have since adopted it with the `aws-lc-rs` provider and the license entries.
The checks named at the time were:

- the TLS provider choice: rustls deprecates `ring`, and `aws-lc-rs` needs
  a build measured on every target;
- allow-list entries for the ISC and BSD-3-Clause crates;
- paced 60 Hz latency on real networks;
- IPv6 between two machines: [IPv6 loopback](../tools/quic-trial/README.md#ipv6-and-windows)
  rooms matched on one PC, but WSL and Windows there linked over IPv4 only;
- Android.

### Host-routed and direct rooms

The second slice of the [QUIC trial](../tools/quic-trial/README.md#three-and-four-peers)
runs rooms of three and four processes, each with its own machine, paced
at 60 Hz. In a host-routed room each guest links only to the host, and the
host relays every other port's entries as they arrive, each port in its own
window. In a direct room every pair of peers is linked. A host-routed host
hears every hello before it answers, so a wrong key, contract, delay or
seat in any peer stops the whole room before any peer boots. A direct room
refused the same faults in its last peer, but a fault between two later
peers was found only after an earlier peer had booted. Each pinned key is
bound to its seat, so a peer cannot claim another peer's ports. When a
guest leaves or goes silent, the host finds the first request no peer
can run with that guest's inputs, its held entries plus the delay. As the
owner chose, the room goes on: from there every peer runs that guest's
ports at rest, and the host tells the other guests on a stream it waits to
see acknowledged. Every remaining peer switched at the same request and
matched a plain run with the same switch to the end. A host setting
stops the room at that request instead, as the trial first did. When the
host itself leaves or is lost, a standby guest takes over. The host
agrees up to two at setup from the guests that offer, first to last, and
gives every guest their keys and seats, and each standby guest every other
guest's, so rooms of invited guests survive the host's loss as well. If
the first standby guest is lost with the host, the second takes over once
it and the other guests have tried the first for a fixed window. The
other guests link to the standby guest that takes over, under a new
epoch, and pool what they hold of every seat that is gone, the host's and
any guest's that did not link; the room stops where those inputs end, as
for a guest's departure. A guest or the host can ask for a pause: the
host picks a request no peer can have passed and withholds later entries
from each guest until it has heard of the pause.
Every peer waits there, and the host resumes them together once all wait.
Every peer then matched a plain run at every field, also at delay 1 under
30% loss. A guest whose link drops can link again with its pinned key within a
configured window. Unless a stop or pause is already agreed, the host
keeps its seat meanwhile, checks the hello as at
setup and gives the link a new epoch. Every peer then matched a plain run
at every field. After the window the room stops as for a departure.
A guest that restarted and lost its machine can take the seat back the same
way: the host sends its confirmed machine state and the guest's own held
entries, and the guest runs on from the host's next request. Every peer,
the restarted one from there, then matched a plain run.
A host-routed host can also give each guest seat an invitation instead of
a pinned guest key: its address, key pin and seat, the guest's seat, an
expiry and a secret. The guest pins the host from it and shows the secret
only inside that TLS session, and the host binds the guest's key to the
seat on first use. Expired, wrong, reused and forged invitations stopped
the room before it booted, and no peer printed a secret.
With latency injected under QUIC, the host can choose the delay at setup
from its links' round-trip estimates: the longest round trip in requests,
plus one. In one round with 10 to 50 ms each way, clean, with loss and
with jitter, that kept 49 of 54 rooms on pace, where a fixed delay of 2
left every 25 and 50 ms room late for every request. The miss rate varied
between runs, a room that fell behind never caught up, and jitter often
needed more margin with four peers. The host can also raise the delay
during the session, at a pause of no length that every peer agrees: the
requests the raise leaves without a new entry hold the last one applied,
so no entry already sent is skipped or replayed. When latency rose from 10
to 50 ms, in one round of five rooms a size, all five two-peer rooms
that raised the delay kept pace, and none of the ten rooms without it
did. Three of five four-peer rooms fell behind after the raise, which
starts their pacing again, for a cause not yet established. The trial
does not lower the delay, which would skip or merge entries already sent.
A peer can also [run ahead with rollback](../tools/quic-trial/README.md#rollback-over-the-transport):
it runs each request on its pace with a remote entry it lacks predicted
as that port's last held entry, keeps the machine state from before every
unconfirmed request, and on a different entry restores the state before
the first wrong request and runs forward again, reporting only confirmed
digests. All 80 rollback and delay rooms in two rounds matched a plain
run, but no rollback room kept 60 Hz pace on the 4-vCPU container: a
request already took about 11 ms of the 16.7 ms field there, and each
misprediction runs requests again. Rollback rooms with almost no
mispredictions fell behind too, for a cause not yet established. On that host
the delay profile, with a delay that covers the round trip, is the one
that keeps pace; real-GPU headroom for rollback is still owner-only
evidence.

On IPv4 loopback in a 4-vCPU cloud container, all 60 runs matched a plain
run at every field: 3 and 4 peers, both topologies, with no faults, 10% and
30% loss, 30% loss with reordering, and malformed datagrams. A relayed
entry between two guests took 0.2 to 2.6 ms at the median, against 0.1 to
0.2 ms over one link. Under 30% loss its median rose to about 5 to 6 ms, because
it can be lost on either link. A guest sent about 20 KB over 240 fields
whatever the room's size, and the four-peer host sent 116 to 125 KB. In a
direct room every peer's upload grew with the room. Four machines on four
vCPUs made some peers start requests late, so the four-peer figures
include CPU load.

Decision: build standalone rooms host-routed first. Only the host must be
reachable, guests need one link and a fixed upload, and admission happens
in one place before boot. Keep direct links as a later option for rooms
where the extra hop matters. Measure that hop on real networks, together
with the paced latency above, before choosing it.

### Two-player rooms

[`pinch64-room`](../crates/pinch64-room/src/lib.rs) is the first product
slice of these rooms: two players, delay mode, one or more ports each. The
[player service](../crates/pinch64-player/README.md#rooms) hosts, joins and
plays a room in real time, and the desktop player has [screens for
it](../crates/pinch64-slint/README.md#play-with-another-player), where the
host plays port 1, the guest port 2, and the delay is 2 requests or what the link needs. `pinch64
cartridge room`, in headless builds with the `room` feature, hosts or joins
with a controller script ([qualification](TESTING.md#network-rooms)).

- **Way in.** The host listens at its addresses and gives out one invitation
  with them, its certificate's SHA-256 and a random secret. The
  certificate and secret are new for every room. The guest accepts only that
  certificate and shows the secret inside the encrypted link, so it needs no
  key of its own. The invitation admits one guest, and only while the host
  waits. It is a bearer credential: whoever reads it can join.
- **Addresses.** The desktop player's invitation names up to eight addresses
  of its computer: the ones that the system sends from first, then those of
  other networks, IPv4 before IPv6. So a VPN or a second network does not
  hide the host, and whoever gets the invitation learns those addresses. A
  host with one address listens only there, otherwise on every interface. A
  guest tries the next address after 250 ms, or at once when one is no way
  in, and stays with the first that proves to be the host. If one is another
  computer or refuses it, the rest have three more seconds.
- **Internet.** A host can name one more address and take a port of the
  player's choice (`RoomInternet`), for a router that forwards that port. The
  address comes second in the invitation if it isn't one of the host's own, and its port can be another one than
  the host listens at. Pinch64 asks no router and no service, and tests nothing:
  a wrong address shows only as a guest without an answer. Such a room takes no
  knocks and announces nothing, because a router can pass strangers off as
  computers of the local network. The desktop player refuses
  private, shared and reserved addresses, and remembers the last one in the profile.
- **Nearby.** A host can also let in players of its local network who have no
  invitation. The desktop player's hosts do, but not over the internet.
  - *Finding.* The host announces its address and port by multicast DNS
    (`_pinch64._udp`), under a random name and only on the networks of its
    addresses. The announcement names no game, player or computer and holds
    nothing of the invitation. A guest that searches gets the addresses.
    Only private, link-local and loopback IPv4 addresses count, and nobody
    can knock from another one, as the host sees it. A router that puts its
    own address in place of the sender's can hide where a guest is.
  - *Being let in.* Anyone can announce anything, so an announcement proves
    nothing. The guest knocks over an encrypted link, both players see the
    same six digits, and the host's player lets the guest in or turns it
    away. Only a guest who was let in learns the terms. The guest's player
    confirms nothing: a false host can let it in at once, so the digits must
    stay in sight until the players have compared them.
  - *Why the digits can be trusted.* A computer between the two has another
    certificate towards the guest, so the digits differ but by chance. The
    host commits to its random number before it sees the guest's, and shows
    it only to the guest that its player is asked about. Without that, the
    computer between could knock again and again until the digits fit. A
    host takes ten knocks in all. Each of them, and each time the guest's
    player tries, is one chance in 1,000,000 for that computer. It can make
    the guest's try fail without digits, so a guest must not try again by
    itself.
  - *Bounds.* One player at a time waits at the door, for at most two
    minutes, and the invited player still comes first. Anyone on the network
    can knock, and so use up the ten or keep other uninvited players
    waiting. The invitation then still works.
- **Terms.** The host sends its [session contract](#deterministic-session-contract)
  and the guest's ports. The guest answers with the contract of what it
  would boot. On any difference neither gets a room, and both learn every
  difference. The invitation stays good, so the guest can try again. The terms
  name the timing profile and whether RSP code is compiled. Rooms use the engine of a
  game alone ([D34](DECISIONS.md#d34-delivery-boundaries)): the fast one on x86-64 and
  the exact one elsewhere. RSP code is compiled only on x86-64 too, unless a developer
  changes either. So an x86-64 player and one on another processor don't get a room. No
  ROM or firmware is sent. A save or Pak that the terms name is sent only if the
  host adds it (**Progress**), and must otherwise already be the same file.
- **Play.** An entry is what a player holds when a request is about to run,
  and it applies the agreed 0 to 15 requests later on both sides. Every
  datagram repeats all entries the other player is not known to hold, and
  an unanswered one goes out again after 10 ms.
- **A cut link.** A player not heard from for 5 seconds is away. Its
  remaining entries apply and then the game stands still. The guest tries to
  reach the host again from a new socket, at the address that worked before,
  in tries of 2 seconds. It shows a key that both worked out from their first
  connection's TLS secrets, and must find the same certificate. The host
  takes no other guest meanwhile. What the two hold of each other's entries
  did not change, so the game goes on where it stood, also in a pause. A guest
  that did not hear that it was let in says so and tries again.
  A new connection is needed because QUIC probes an old one at growing
  intervals: over a loopback relay, a break of 3 or 9 seconds took over 5
  seconds more to notice, and one of 14 or 25 seconds more than 40. There is
  no limit: either player can choose to go on alone, which can't be undone. A
  host that did so tells the guest whenever it comes back, until its own game
  ends. A guest that did so, a game that ended while the link was cut, or a
  program that ended without a word leaves the other player waiting until
  that one chooses too. A guest that the host hears before it noticed the
  break is refused and tries again.
- **A silent guest.** A computer can stop running the game while its link
  lives on. The host is offered the same choice then, once the game has stood
  still for that guest for 5 seconds. That is as long as it takes to notice a
  cut link, so the host waits equally long for either, and a short hitch
  offers nobody up. Nobody is dropped without that choice, because a slow
  computer or link can look the same. If the missing controllers come, the
  offer ends and the game goes on where it stood. The guest that is given up
  hears that the room is over. A guest whose host is silent can only wait or
  leave: with more computers, the host can itself wait for another guest. A guest that
  sends one entry in just under 5 seconds is never offered up.
- **Parting.** When the other player leaves, or this one goes on alone, the
  remaining entries apply and then the other's ports stay connected
  with the controllers at rest. With two players no agreement is needed:
  the one that is left is the only machine that goes on. If a player goes
  on alone and the other one does so too, they play different games.
- **Delay.** A host can fit the delay to its guest's link. Before it sends
  the terms it measures ten round trips and leaves out the three longest,
  because a lost packet takes far longer there than in play. The delay is the
  longest of the rest in requests plus one, as in the
  [trial](#host-routed-and-direct-rooms), but no less than the delay it was
  given and at most 15. Over loopback that is 2. A link that is disturbed
  more often while it is measured gets a longer delay than it may need, and
  one that stands still now and then can get one that is too short. The
  delay is then a term like any other and does not change in play. With 25 ms
  each way on loopback, a host at a fixed delay of 2 waited at every request,
  and with 50 ms both ran 49 requests a second. At the fitted 5 and 8 neither
  waited in 369 requests.
- **Reserve.** What the delay has beyond the way there and back is a reserve
  against late entries. Who has it depends on when each player's requests
  begin, and that stays as the start left it, so one player could wait at
  every late entry while the other had time to spare. Every datagram now also
  says how early the receiver's entries lately arrived. The player that has
  less of it makes its requests up to 0.25% longer until both have the same.
  Right after a start or a cut link it stands still once instead, as far as it
  isn't late itself. Jitter can make both fall back in turn, by far less than
  0.25% on average.

  Two players in network namespaces of one computer, joined by a virtual Ethernet
  with 70 ms each way, jitter with a deviation of 20 ms and 3% loss, ran about
  2,050 requests of an authored guest, at a delay of 13 before and 12 after:

  | | Waits over 16 ms, host and guest | Sound breaks, host and guest |
  | --- | --- | --- |
  | Before | 343 and 0 | 114 and 5 |
  | Shared | 37 and 7 | 12 and 5 |

  The guest's own sound breaks about 5 times in that time without a network.
- **Speed.** The games run in step, so the slower side sets the speed of
  both. Every datagram says in a byte how much of the time that the game has
  the sender's computer needed to run it, over the last two seconds of play:
  all but the rests that keep the pace and the waits for the other player. A
  game below 95% of its speed is slow because of each computer that needed
  98% or more. If neither did, it is the link if at least half of the missing
  time went into waits for the other player and the way explains them: with a
  delay of `d`, `d` + 1 requests take at least one trip and the work on one
  request. The way is the least round trip of the last two such times,
  because it seems far longer for a while after a computer stood still.
  Otherwise it is not known: that can be a link or a computer that stood
  still now and then. The first two seconds after a start and the time while
  a link is cut or a guest is silent are left out. In a wait of a quarter second, a player who has
  acknowledged every entry by then and gives none itself has a computer that
  is behind. If not, that or the link can be the reason.
- **Pause.** Either player can ask for one in an entry. Both stand still
  after the request where that entry applies, without another message. The
  first further entry of either player resumes both, so one that lags may
  not stand still at all. Every entry up to the
  paused request was taken before its player could know of the pause, so a
  pause asked for in one of those is the same pause. If the one who paused
  leaves, the game stays paused until the other resumes it. This needs no
  host's decision, unlike the [trial's](#quic-trial) pause for more players.
- **Restart.** Either player can ask for one in an entry, also to go on from
  a pause. Both reset their console after the request where that entry
  applies. As after any reset, the cartridge keeps its save and clock, which
  are the same on both sides. Asked for twice before it comes, it comes once.
  The requests keep counting, so entries on the way apply after the reset,
  and the checks go on from those before. While a game known to need its
  Controller Pak writes to it, neither resets and both go on. Both check
  the card after that request. [Free64Doom v0.23](HARDWARE_RESEARCH.md#free64doom-v023)
  can leave a valid but empty directory while writing a save. From the
  first change to its card, wait for the game's note or for 300 requests
  with no further change, the same quiet period as for writing a Pak to
  disk. An unchanged starting card needs no wait. Both count guest requests
  from the same starting card, even though only the host writes to disk.
  The card must still pass the game's structural checks.
- **Check.** Every entry also carries 32 bits that stand for what its
  player's machine did before it: the CPU's general registers, program
  counter and clock after each request, and all the sound it made. Two
  machines that differ once keep different checks. Both players compare the
  same two entries at the same request, so both learn there that their games
  no longer match, and the player stops for both. This is not the
  [canonical state hash](#deterministic-session-contract): it costs
  microseconds and never waits for a GPU, but a difference in RDRAM counts
  only once the game acts on it. A machine that halts sends no more checks.
  If only one does and no earlier check differed, the other player goes on
  alone. The comparison finds faults and not cheating.
- **Progress.** Controller 1 has a Controller Pak if the game has no save on
  its cartridge, [doesn't keep its progress
  there](HARDWARE_RESEARCH.md#games-with-a-cartridge-save) or is in the
  [table of games that need one](HARDWARE_RESEARCH.md#controller-accessory-recommendations).
  The Pak is the host's, also where a guest plays controller 1. No other
  controller has a Pak. The host
  chooses what the game's cartridge starts with: the progress of its last room
  with the same game, which is the default and the beginning if there is none,
  a copy of its save of ordinary play alone, or the beginning. The Pak
  starts from its last room too, or else is a new one, because a Pak of play
  alone can't be used yet. The terms then name the save and the Pak by their
  SHA-256, and the guest takes those over into its own. The bytes come
  only after everything else agreed, and the guest checks them against the
  terms. The host opens the room once the guest says that its machine has
  them, so that both start together and the fitted delay still holds. Whoever
  the host lets in can get both, also without the game if they changed
  their Pinch64. The guest keeps the bytes in memory for that game.

  The host's player keeps what the game saves in files of its own in the
  profile, one for the cartridge and one for the Pak, apart from play alone,
  and with cheats apart from that again. A
  room only replaces a file once the game changed what is in it, so waiting for
  a guest or playing without saving loses nothing, and the replaced progress
  is retained as for any save. A game that uses both can so go on with one
  of them older than the other, if it changed only one since. A damaged file and its backups are moved aside
  first, when the player chose to go on without them.

  Only what both machines agree on is written: a request counts once the
  other player's entry with a matching check arrived, which is up to the
  input delay and one request later. Without the other player, the machine
  that is left decides alone. A cartridge save is written once it stood still
  for half a second or after 10 seconds. A Controller Pak is written after
  5 seconds or 20, because a game can pause for longer between the pieces of
  one save. Hexen did so for 3.5 seconds, and it rejects a Pak with only some of
  them. If the host's player crashes before that, the file still has the save
  before. Both are also written in a wait for the other player, a pause,
  a stop and the end, even in the middle of a save. In play a change is not
  written at once, because a write to the disk delays both players. What
  was not yet agreed on when the host ends the game or the machines are
  found to differ is dropped.

  A pause can leave only part of a new save in the file. For each file the
  host keeps a [recovery copy](../crates/pinch64-player/README.md#writes-copies-and-recovery) of the
  last version it wrote that the game left unchanged for 600 further agreed
  requests. A restart can leave an unfinished part standing that long, so
  the copy from before the interruption stays too, until another such
  restart. This is an estimate. Opening the next room still checks the
  active file and never substitutes a recovery copy automatically.

  The guest keeps nothing. The next room together goes on only where the
  same computer hosts. A BPS patch is applied on each computer from its
  own file, and the terms name the result and the patch. Save states and the
  speed controls do not work in a room.
  A write that fails leaves the last file as it is and is tried again: every
  10 seconds in play, and every 2 seconds in a pause, in a longer wait for the
  other player or after a stop.
  `RoomView::unkept` tells the host's player, who is asked before the end of the
  game loses that progress. The end writes first. If that fails, the room stays
  open and paused for both players, also when no write had failed before, and
  the host's player can try again or end the game without that progress. A
  write that fails leaves the last file as it is. What becomes agreed on only
  after that first write, as over a slow link, is written as the room closes.
  If just that second write fails, the other player is gone and the game can't
  go on, but it stays, stopped, and the host's player is asked in the same way.

  The host's player can export the progress that both machines agree on to a
  new folder that they choose, with the receipt of **Copy saves…**. It
  replaces neither a save nor the kept progress. Using it in play alone takes
  an import, with the review that any import gets. A copy made while the game
  saves can have half of that save, and one made in play instead of a pause
  delays both players while it is written. The guest can't export.
- **Cheats.** The host's cheat codes are in its terms, and the guest takes
  them from there: it needs no cheat file, and its own would not count. Both
  apply them before every request, as in play alone, also after a restart.
  The guest checks each code as if it came from a file, so it can only write
  to the memory of the game. A host can still send so many that the game runs
  slowly. `RoomView::cheats` tells the guest's player that there are any.
  Nobody has a GameShark button in a room.
- **Pace.** Each player runs at the game's own pace and repays a wait for
  the other's entry like any other lag. The one who is ahead waits, so both
  go at the speed of the slower.
- **Bounds.** Setup messages, connections waiting to be admitted, entries
  held and every step of the setup are limited. A datagram that no player
  sends ends the link. Eight connections without the invitation, renewed
  every 5 seconds, can still keep the guest out; the guest then hears that
  the host is busy. They can also keep out one that tries to come back, which
  goes on trying.

Adopted for this slice: Quinn 0.11 on rustls with the `aws-lc-rs` provider,
the [maintained default](DEPENDENCIES.md#cargo-graph). Run on Linux x86-64
only. Two real machines over IPv4 and IPv6 stay open, as does building the
provider for Android. Also left for later slices: changing the delay during a
game, joining a running game after the guest's program ended, a host whose
address changed, and progress for a guest to keep.

### Rooms with more computers

`pinch64-room` can also open a room for two or three guests, so that up to four
computers play. The room is [host-routed](#host-routed-and-direct-rooms). The
[desktop player](../crates/pinch64-slint/README.md#three-or-four-computers) offers
them, with one player on each computer that joins if there are several. What
[two-player rooms](#two-player-rooms) say holds here too, but for this:

- **Places.** The host's terms name each guest's ports. Guests take the places in the
  order in which they come, by the one invitation or by knocking. Whoever
  has the invitation can take several of them. The guests settle the terms
  side by side, and the room opens for all at once when every place is taken. A guest who goes before that leaves its place to the next.
- **Play.** The host puts everybody else's controllers for a request into one
  entry for each guest, once it has them all, and sends that. To a guest, the
  host is one player with all the other ports. Pauses, restarts and checks are
  part of the entry, so everybody meets them at the same request. A machine
  that differs from the host's stops the game for all.
- **Going on from a pause.** The first further entry of any player resumes
  everybody. The host can't pass it on while others stand still, because theirs
  are missing. So every datagram also says how far the first player got.
- **Delay.** The room has the longest delay that one of its links needs. An entry
  that goes from one guest to another is never later than one round trip
  of the first's link, because the guest that gets it begins as much later as
  the host's message takes to it.
- **A guest who leaves.** From the first entry that the host doesn't have of it,
  its controllers rest in everybody's game. The host alone decides that
  request, so the others need no agreement.
- **A cut link.** Everybody waits until the guest is back or the host goes on
  without it. The host tells the other guests whose link it is, again every
  quarter second. They can only leave.
- **Silent guests.** The host alone is offered to go on without them. Only
  those whose own controllers are missing count, not others who wait for them
  too. It gives up everyone who is away or silent at that moment.
- **A guest who breaks the protocol.** The host refuses whatever the others
  would, before it passes it on, so only that guest is out.
- **A host who leaves.** The room is over. Each guest can play on alone.
- **Load and reserve.** The host tells each guest the highest load and the
  least reserve of all the others. The player with the least reserve falls
  back until it has as much as the next.

Tests over loopback cover rooms of two, three and four with lost datagrams, a
cut link, silent guests, departures, pauses, restarts and a machine that differs. A model
without sockets covers links that lose, repeat and reorder. Nothing here was
tried between physical computers, or for its speed.

### Observed envelope

This is what the [QUIC trial](../tools/quic-trial/README.md#results) has
shown as of December 2026 (main at 61876070). Every room ran the trial's
history guest, a small test program with all four ports connected, mostly
for 240 fields. No commercial game has run over the trial, and none
of this is product code. [Two-player rooms](#two-player-rooms) describes the
product slice.

| Area | Observed | Not observed |
| --- | --- | --- |
| Platforms | Linux in a 4-vCPU cloud container; Windows 11 and WSL on one 8-core PC | macOS, Android, two separate machines |
| Address families | IPv4 loopback; IPv6 loopback in WSL and on Windows; a global IPv6 address between peers all in WSL or all in Windows; IPv4 between WSL and Windows over the PC's LAN address; IPv6 between WSL and Windows, which did not link | IPv6 between machines; mixed IPv4/IPv6 rooms |
| Transport | Quinn 0.11.12 over UDP, TLS 1.3 with pinned self-signed keys or invitations | NAT traversal, restrictive or carrier-grade NAT, blocked UDP, signalling, a separate relay server (for example TURN) |
| Topology | 2 to 4 peers, host-routed and direct, a peer holding one or more ports | Spectators |
| Network profiles | Injected loss (for example 5, 10, 30 and 50%), reordering, malformed datagrams, one-way latency with jitter (10 to 50 ms at 60 Hz; up to 500 ms at 20 Hz), latency rising from 10 to 50 ms | Real internet paths, Wi-Fi, address or interface changes during a session |
| Timing modes | Fixed delays (for example 0, 1, 2, 4 and 8), a delay chosen at setup from round trips, one raise during a session, rollback with a window of 8 (2 and 4 peers, host-routed) | Lowering the delay; more than one raise; a raise or rollback combined with a pause, rejoin, restart or host loss; rollback with a departure; peers mixing delay and rollback; rollback that keeps 60 Hz on the container's CPU |
| Recovery (host-routed rooms only) | Departure with neutral controls or a stop; pause and resume; rejoin within a window; a restarted guest resuming from the host's state; host loss, where a standby guest (up to two agreed) takes over and stops the room at a common request | Any recovery in direct rooms; play continuing after the host's loss; any room with a save or Pak; resync after a digest mismatch |

Every recovery case the trial's room driver runs matched, on its slice's
final build, a plain run with the same switch or stop; a restarted guest
matched from its resume. One uneven host-loss room under a chosen delay
matched in state but could not show pooling; three reruns passed. Every
refusal at setup (keys, contract, delay, seats, invitations) stopped a
host-routed room before any peer booted. The cases known to fail are listed under the trial's
[Not covered](../tools/quic-trial/README.md#not-covered). The delay,
raise and rollback pacing figures come only from the cloud container,
where a request took about 11 ms of the 16.7 ms field, the trial's hash
of the whole state included. The WSL and Windows runs checked matching
and link latency; there, a Windows peer linked to WSL peers waited for an
entry at nearly every request, for a cause not known. None of this
predicts real networks or real-GPU hosts.

### Later features: dispositions

M6-05 records a disposition for each later feature; the policy behind
them is under [Pacing, interruption and later features](#pacing-interruption-and-later-features).
None is adopted into the product. Each one is reopened only on the
condition given.

- **Controlled resync: deferred.** The trial sends a restarted guest the
  host's confirmed machine state and the guest runs on to match, which
  shows the transfer. A resync after a mismatch also needs the product's
  digest and divergence path (see the
  [session contract](#deterministic-session-contract)), bounded bytes and
  time measured with a commercial game's state, and every peer checking
  the result. Reopen when the product has room sessions under
  [M6-04](https://github.com/boburning/pinch64/issues/412).
- **Spectators: deferred.** A spectator needs the state import above plus
  a confirmed input stream for a peer that owns no port and never holds up
  confirmation. The trial has no such role. Reopen after product rooms
  exist and players ask for it.
- **Late join: deferred.** The session contract keeps topology fixed
  online until every transition can be ordered, agreed and replayed, and
  trial invitations work only at setup. Resuming a seat the host kept
  shows how state arrives, but a new player taking a port mid-session
  depends on how each game handles a controller appearing. Reopen with
  per-game evidence and a reassignment flow with explicit host and player
  approval.
- **Host migration: deferred (trial only).** In host-routed trial rooms,
  pinned or invited, a standby guest agreed at setup takes over after the
  host's loss and the room ends consistently at a common request. The
  product does not adopt it: play does not continue after the takeover;
  machine state, saves and Paks stay with each peer; a host lost during
  a pause or while a switch to rest is on the way fails the room; the
  standby guest is chosen by lowest port without checking that every
  guest can reach its address; a second standby guest that cannot reach a
  live first one splits the room, and so does a standby guest whose own
  link to the host alone fails; losing every standby guest fails the
  room; and late detection of the loss is untested. Reopen once product rooms exist, with those gaps closed or
  accepted.
- **Confirmed replay sharing: deferred.** Headless runs already record their
  setup and input script in one file (`--movie-out`), and the headless
  [rollback reference](TESTING.md#rollback-reference) reports a trace of
  confirmed requests. Sharing one from a room needs negotiated setup,
  consent and output without ROM, firmware, credentials or saves, as
  [below](#pacing-interruption-and-later-features). No network trial was
  run. Reopen with the product's replay format.
- **Public matchmaking: not pursued.** It needs a hosted service,
  moderation and an operator, which this package does not authorize.
  Private ways in (LAN discovery, direct endpoint entry and invitations,
  with short codes still to be evaluated) remain the plan; only pinned
  keys and invitations exist, and only in the trial. The permission and operating-cost
  analysis that must precede any hosted commitment (see
  [Standalone rooms and networking](#standalone-rooms-and-networking)) has
  not been done. Reopen only with an owner decision on hosting and its
  costs.

### Pacing, interruption and later features

Use an externally owned, measured policy over RTT/jitter/loss/reordering,
input arrival, rollback depth/cost and CPU/GPU headroom. Bind an adaptive
delay change to an agreed future boundary, preserving already scheduled input.
Use hysteresis and slow recovery. Separate temporary catch-up wall-clock
pacing from deterministic execution and from M6-27 quality trials. Keep
startup/fixed qualified quality initially. Later accept host-only controls
independently where state, visual continuation, latency and transition cost
are scoped and qualified. Respond to sustained inability to keep up with
bounded waiting, an agreed safe delay profile or a clear pause/end action;
do not silently change guest timing, skip guest effects or stretch the buffer
without limit.

A connection interruption may consume only the bounded prediction headroom.
Pause coherently when that runs out. Resume the same session only after
authenticating replacement connectivity and confirming epoch, ownership,
checkpoint/hash and input history. In the LAN/direct first slice, an
interruption beyond tested bounds can end safely with a recovery copy.
Coordinated departure or reassignment uses a confirmed boundary and explicit
host/player approval. If changing port presence alters game behavior, retain
neutral controls or agree to reset/stop. Explain actions in player terms
such as reconnecting a controller or rejoining the room.

Delay-confirmed spectators or late join need bounded, consented checkpoint
and confirmed input import. A spectator owns no guest port and must not hold
up confirmation. A late-joining player needs a game that can handle that
transition and explicit reassignment. Host migration needs a new authenticated
epoch and agreement on saves, confirmed inputs and recovery owner. Replay
recording uses confirmed inputs and negotiated setup with optional validated
checkpoints and no ROM, firmware, credentials or saves in default shared
output. Disclose when a separate progress copy is required to reproduce it.
Public matchmaking, moderation, relay-only privacy options and always-reachable
hosting are separate decisions after the private flow is qualified.
