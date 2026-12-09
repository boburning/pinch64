# Multiplayer audit and research

Source review on December 8, 2026 (Eastern time). The Pinch64 baseline is
[`0054b1a`](https://github.com/boburning/pinch64/tree/0054b1a1ff768faf51fdb31071d8a067420fc450).
This evaluates implementation, tests and public planning evidence. It records
no new gameplay, frontend, device or network measurements. Comparator findings
refer to the linked source or release. Issue reports are leads for qualification.

## Pinch64 baseline

| Area | Observed implementation and evidence | Gap and delivery owner |
| --- | --- | --- |
| Four ports and guest polling | The SI/Joybus decoder walks channel positions and handles line reset, and channels 0–3 accept a controller payload when that port has a controller; channel 4 can be EEPROM. Port 1 always has a controller; each port has its own Pak slot. The machine holds one input per connected port, with a guest-tick observation and sampling at the SI read request. The host hands in ports 1–4 before running to a guest VI field. Signed analog axes and digital button bits are wire values for that port. [SI](../crates/pinch64-core/src/m1/si.rs) · [Joybus](../crates/pinch64-core/src/m1/si/joybus.rs) · [host field](../crates/pinch64-host/src/cartridge.rs) | The core and host model a Controller Pak or Rumble Pak per port (#35); libretro offers them on each port, the desktop on port 1 only. Libretro connects them from the frontend's port devices and the desktop from its gamepads. Desktop cartridge scripts, recordings and traces hold ports 1–4 (#441). Offer Paks on ports 2–4 in the desktop. Check #343's absent-accessory acceptance under the same model. M2-06 owns modeled behavior and M4-02 owns product input. |
| Host input and local play | SDL desktop uses fixed keyboard mapping for port 1 and puts each SDL gamepad in the lowest free of ports 1–4. Android has a single keyboard/gamepad accumulator and field handoff, plus mapping unit tests. Libretro polls ports 1–4, offers None for ports 2–4 and follows the frontend's port devices. Tests exercise the diagnostic adapter paths and current cartridge entry points. [Desktop input](../crates/pinch64-desktop/src/input.rs) · [Android input](../android/app/src/main/kotlin/io/github/boburning/pinch64/Controller.kt) · [libretro ABI](../crates/pinch64-libretro/src/frontend.rs) | No four-seat product flow, device identity/reconnect, or per-player mapping. Libretro has per-port Pak and rumble core options; the desktop has port 1 only. M4-02/05/06/09. |
| Determinism and replay | Machine snapshots and ordered state digests exist. M1-05 closed on scoped diagnostics. Core fixtures cover pending EEPROM, FlashRAM, PI/AI, VI and Controller Pak state. Production IPL3 probes include controller-to-audio, controller-to-EEPROM cold restart and a stock mempak path. The baseline has reference, executable CPU IR and optimized RSP behavior on covered work, with positive backend coverage and trace gaps documented. [State API](../crates/pinch64-core/src/diagnostic.rs) · [fixtures](../crates/pinch64-core/tests) · [M1-05](https://github.com/boburning/pinch64/issues/25) · [M2-06 evidence](https://github.com/boburning/pinch64/issues/31) | Internal digest/replay coverage does not qualify a portable protocol, independent-process cross-OS play, canonical GPU equivalence or every cartridge/device. There is no synchronized input log, speculative frontier, reconciliation or resync product. M2-06/M3-03/M6-03. |
| Accelerated execution and host determinism | M3-01 and M3-02 were active on the board. The reviewed Cargo workspace has no Cranelift integration. D18 retains paraLLEl-RSP as an external comparator. Demand compilation, lifecycle, host-native coverage, persistent preparation and broader AOT are staged. [Dependencies](DEPENDENCIES.md) · [D18/D21](DECISIONS.md) · [M3-02](https://github.com/boburning/pinch64/issues/2) | Treat reference/IR comparisons as scoped evidence. Require actual native execution and fresh restore on each claimed backend. Prepared code, alternate exports and ARM64 build checks supply no online equivalence claim. M3-01/02/03 and M6-03. |
| Graphics and checkpoints | paraLLEl-RDP submits guest work synchronously at the current host boundary and scans out VI fields. Hidden RDRAM is machine state and the shim transfers it in both directions; it can inspect TMEM. Host snapshot/restore expressly refuses a mounted renderer. The repo has command, texture and scanout fixtures. [Host checkpoint](../crates/pinch64-host/src/cartridge.rs) · [shim](../crates/pinch64-rdp/native/shim.cpp) · [hidden state integration](https://github.com/boburning/pinch64/pull/369) · [fixtures](../crates/pinch64-rdp/tests) | No complete renderer-backed state import/export or subsequent field equivalence; inspecting TMEM and copying hidden bits is insufficient. M3-05, with M3-06 covering the frontend context. |
| Persistence and effects | Modeled cartridge EEPROM, SRAM and FlashRAM and Controller Paks (port 1 on desktop, each port in libretro) have cold/load paths for covered hardware. Desktop accepts separate file paths, uses current committed chip/Pak bytes and has one in-memory state slot when no renderer is attached. Libretro exposes stable frontend-owned save RAM including the current Pak envelope, and imports before initial execution. Current publication serves normal play. [Core tests](../crates/pinch64-core/tests) · [Desktop adapter](../crates/pinch64-desktop/src/cartridge.rs) · [libretro save buffer](../crates/pinch64-libretro/src/save.rs) | Cartridge/Pak hardware commits are different from online confirmed effects. No per-port Pak ownership, speculative isolation, full crash journal or multiplayer policy in code. M2-06/M4-03/M4-06/M6-03. |
| Libretro, rewind and Auto | Authored M0/M1 programs serialize, but cartridge serialization size is zero. Cartridge Vulkan support is an interim internal headless device with software frame delivery, not the planned frontend-owned Vulkan context workflow. No implemented rewind/runahead, netplay or shared Auto controller was found in the reviewed workspace. [libretro adapter](../crates/pinch64-libretro/src/frontend.rs) · [frontend README](../crates/pinch64-libretro/README.md) · [D22](DECISIONS.md#d22-delivery-boundaries) | Real frontend multiport, all state purposes, output isolation, measured stable serialization, and actual frontend qualification are open. M3-06/M4-06/07/08. |

The [repository plan](IMPLEMENTATION_PLAN.md) already
required four local ports, guest time, canonical state and many restore
invariants. At review, the live M2 and M3 foundational cards were active,
M4 multiplayer and adapter cards were Backlog, M5 diagnostics and inventory
were under way, and M6 rollback and communication hardware had no dedicated
card. M6 had only the two compilation work packages. The baseline
board had 58 items. The audit checked open PR scope, issue bodies and relevant
claims/verification for #2, #9, #12–15, #25, #27, #29–31, #35–41, #343,
and #370. The resulting workstream keeps existing status and milestone
identities. [Project #3](https://github.com/users/boburning/projects/3) ·
[Implementation milestones](IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages)

## Emulator comparisons

| Comparator and evidence | Finding and transfer to Pinch64 |
| --- | --- |
| Gopher64 Rust rollback | The inspected GGRS adapter uses local/remote handles, repeat-last prediction, sparse state saves, a 16-field prediction cap, periodic COP0-register-derived checksums, and Matchbox data channels for rollback versus reliable setup payloads. It drives request processing from VI, uses a reusable savestate pool with renderer and save state, and tracks an audio frontier to avoid replaying delivered PCM. The inspected submit path samples one local handle; that is not a proof of mixed local/remote seats. Interruption/resumption events and a desync message exist, but do not establish confirmed recovery or comprehensive hashing. The guide and license are separate from the inspected development revision. Its initial save loader copies player-one progress to peers, including multiple save classes, making explicit sharing scope important. Reuse integration ideas, including the separate audio frontier and buffer reuse, while qualifying full guest effects and pause/recovery independently. The default signaller and operation logs illustrate a privacy choice Pinch64 must make explicitly. [Session](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/netplay.rs) · [VI](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/device/vi.rs) · [State pool](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/savestates.rs) · [Save sync](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/ui/storage.rs) · [Guide](https://github.com/gopher64/gopher64/wiki/Netplay-Guide) · [GPL-3.0 repo and privacy](https://github.com/gopher64/gopher64/tree/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf) · [v1.2.4](https://github.com/gopher64/gopher64/releases/tag/v1.2.4) |
| simple64 and simple64X | Flathub marks the historical simple64 package end-of-life. The old upstream repository could not be fetched. The surviving Windows fork provides inspectable Mupen-based netplay sources and advertises controller assignment, per-game configuration and live Pak swap. Use the fork's source and scoped workflow evidence rather than claiming features or current support for the retired package. [Flathub disposition](https://github.com/flathub/io.github.simple64.simple64/blob/master/flathub.json) · [Fork source](https://github.com/GamesExObscura/simple64X/tree/59673bdcea962732c981fb8610c65ffe224554e9) · [v1.0.0](https://github.com/GamesExObscura/simple64X/releases/tag/v1.0.0) |
| Mupen64Plus and stock RMG | Mupen64Plus documents server-issued indexed inputs, UDP input traffic, TCP registration/settings/save exchange, desync fields and tested Raphnet raw input. The implementation requests queued controller events and sends CP0 sync data. RMG wraps its vendored core and adds GUI session workflows. Useful precedents for delay mode, connection feedback and separating control traffic. Its legacy wire protocol and plugin stack are an unsuitable starting point for Pinch64's restore and trust contracts. RMG port/Pak reports are useful for targeted controls. GPL terms must be checked per component. [Protocol](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/doc/emuwiki-api-doc/Mupen64Plus-v2.0-Netplay-API.mediawiki) · [Core](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/main/netplay.c) · [RMG integration](https://github.com/Rosalie241/RMG/blob/e2bbb66415ef96ffe622b03672eafc11ae7c9e18/Source/RMG-Core/Netplay.cpp) · [v0.9.1](https://github.com/Rosalie241/RMG/releases/tag/v0.9.1) · [Port assignment](https://github.com/Rosalie241/RMG/issues/329) · [Multiple Paks](https://github.com/Rosalie241/RMG/issues/499) |
| Project64 ecosystem | Project64's controller plugin boundary delivers per-port input and plugin-owned accessory calls. Historical AQZ and Kaillera-style integrations belong to a plugin or fork with explicit version/configuration requirements. The author's RMG fork implements lockstep, rollback and authority modes, adaptive buffer estimates, plugin-state capability checks, and deferred save publication. Its own code records a GLideN64 GPU buffer restore limitation and excludes memory from the desync hash. This is useful evidence for gating actual renderer variants and testing hidden feedback, alongside Gopher64's more directly relevant Rust integration. External desktop streaming can support an easy invitation but shifts latency, privacy, bandwidth, and device mapping to a video-streaming host. Keep it a user-provided fallback. [Project64 controller ABI](https://github.com/project64/project64/blob/1e78614f1621b683e39633068897a8f65b6473d8/Source/Project64-core/Plugins/ControllerPlugin.cpp) · [AQZ plugin](https://github.com/CoderTimZ/NetplayInputPlugin/tree/a1029277c9cf20b259ccba5c7950d3ee0ae34070) · [RMG fork integration](https://github.com/CoderTimZ/RMG/blob/843c7cb413d61220988af8a8963da3c93ef9befe/Source/RMG-Core/NetplayNew.cpp) · [Session](https://github.com/CoderTimZ/RMG/blob/843c7cb413d61220988af8a8963da3c93ef9befe/Source/RMG-Netplay-New/Session.cpp) · [r9](https://github.com/CoderTimZ/RMG/releases/tag/r9) |
| RetroArch and libretro | RetroArch owns input-frame replay, input-device negotiation, lobby/relay and savestate transport. The reviewed code rejects incomplete/single-session states for frontend-owned input sync, honors platform/endian restrictions, and can select lockstep based on core metadata and a 32 MiB state threshold. Inspect pinned frontend releases for differences. The stock handshake may warn and continue on a core version or content CRC mismatch and sends the host core's entire save buffer. The reviewed core-info entries for Mupen64Plus-Next and ParaLLEl N64 advertise serialized states, which does not establish rollback. Its C ABI is the integration route, with no need to reuse GPL frontend networking code or implement Pinch64 rooms inside the core. Publish the frontend and actual mode per qualified configuration. [ABI](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro.h) · [RetroArch replay and negotiation](https://github.com/libretro/RetroArch/blob/06b66c23d923f86e7220675f49bbd88b58dbc0bb/network/netplay/netplay_frontend.c) · [E2E harness](https://github.com/libretro/RetroArch/tree/06b66c23d923f86e7220675f49bbd88b58dbc0bb/samples/network/netplay_e2e) · [FAQ](https://docs.libretro.com/guides/netplay-faq/) · [Mupen64Plus-Next metadata](https://github.com/libretro/libretro-core-info/blob/eac3a2784d428444aa2bd472039b5c5540141af1/mupen64plus_next_libretro.info) · [ParaLLEl N64 metadata](https://github.com/libretro/libretro-core-info/blob/eac3a2784d428444aa2bd472039b5c5540141af1/parallel_n64_libretro.info) |
| Dolphin | The ENet host/client implementation assigns port ownership independently of connection identity, covers selectable input authority/buffering, traversal and version/content checks, and has a prepare/ack flow for saves and codes. The client-side lifecycle shows how received data can use session-specific storage before any durable ownership choice. This is a good delay/room/persistence comparator. Its server authority, game protocol and traversal service remain Dolphin-specific. [Server](https://github.com/dolphin-emu/dolphin/blob/d15875a37476671217867c7f794ce903d1993493/Source/Core/Core/NetPlayServer.cpp) · [Client](https://github.com/dolphin-emu/dolphin/blob/d15875a37476671217867c7f794ce903d1993493/Source/Core/Core/NetPlayClient.cpp) · [Traversal](https://github.com/dolphin-emu/dolphin/blob/d15875a37476671217867c7f794ce903d1993493/Source/Core/Common/TraversalClient.cpp) |
| DuckStation | The inspected source has memory save states, renderer-aware state and runahead catch-up. The pad path explicitly describes netplay as future work. Use the emulator as a checkpoint/host-output comparator, with no shipped online claim on this evidence. Check the applicable restrictive license rather than assuming historical GPL terms for present code. [System](https://github.com/stenzek/duckstation/blob/9b7724568c95569128f59ff16a95f2b49c0a1777/src/core/system.cpp) · [Pad](https://github.com/stenzek/duckstation/blob/9b7724568c95569128f59ff16a95f2b49c0a1777/src/core/pad.cpp) · [License](https://github.com/stenzek/duckstation/blob/9b7724568c95569128f59ff16a95f2b49c0a1777/LICENSE) |
| mGBA | Its local link support coordinates separate guest instances at hardware serial events with Qt seat management. It is useful for testing independent instances and timing-sensitive peripheral emulation. N64 couch/online gameplay shares a single logical console and a four-port input timeline, which has different state ownership. [Lockstep implementation](https://github.com/mgba-emu/mgba/blob/c0cc8c24d12c43e1a5b36ff1aee52de10ba0dcc0/src/gba/sio/lockstep.c) · [Frontend](https://github.com/mgba-emu/mgba/blob/c0cc8c24d12c43e1a5b36ff1aee52de10ba0dcc0/src/platform/qt/MultiplayerController.cpp) |

Gopher64's [device assignment](https://github.com/gopher64/gopher64/issues/1282)
and [Transfer Pak persistence](https://github.com/gopher64/gopher64/issues/1442)
reports motivate tests for ambiguous bindings and interrupted, accessory-specific
progress. Don't use peer agreement as a hardware oracle, treat transport
reliability as timing determinism, or inherit the assumptions behind renderer
suppression, checksum scope, automatic updates or save-file publication.

Pinch64's [pinned paraLLEl-RDP standalone tree](https://github.com/Themaister/parallel-rdp-standalone/tree/388d70f5835b352d841d9d9e5a08c5de01470f41)
and [upstream renderer device source](https://github.com/Themaister/parallel-rdp/blob/1cecd042b2619bc505c12bfdc713808386f2b54d/parallel-rdp/rdp_device.cpp)
are the starting points for renderer state. Keep upstream host memory, hidden
memory and TMEM access separate from a Pinch64 guarantee that the whole command
processor and pending effects can be restored. Gopher64's fork offers a
concrete design to compare: it captures the RDP device, TMEM, hidden RAM and
its renderer snapshot, using native layout and copies. That is a source
precedent for local capture rather than a ready portable state contract.
Exact state API, legal reuse, required patches, drain strategy and portable
equivalence remain M3-05 evidence.
[Gopher64 renderer capture and load](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/parallel-rdp/interface.cpp#L929-L975)

## Networking and rollback candidates

| Candidate | Disposition and decision test |
| --- | --- |
| GGRS | First rollback library to prototype for standalone, based on Gopher64 evidence and Rust-native save/load/advance requests, sync-test, checksums, transport substitution, multi-handle sessions and spectator machinery. It owns neither state nor application auth/saves. The inspected development revision provides runtime local input delay changes by repeating inputs into new gaps or dropping inputs that fall in removed frames. Verify that semantics and its released version can meet the negotiated scheduling contract, including simultaneous seats. Endpoint disconnect can remove every handle on that endpoint. Test field/tick ownership, grouped seats, bounded fixed/adaptive profiles, resync/rejoin behavior, determinism, and cost. Retain the simple delay harness as the control. MIT/Apache-2.0 declared. [Source](https://github.com/gschup/ggrs/tree/5ad0e634f98ddb7dd80aff9329a4b454e8945b45) · [P2P lifecycle](https://github.com/gschup/ggrs/blob/5ad0e634f98ddb7dd80aff9329a4b454e8945b45/src/sessions/p2p_session.rs) · [Change history and checksum fixes](https://github.com/gschup/ggrs/blob/5ad0e634f98ddb7dd80aff9329a4b454e8945b45/CHANGELOG.md) |
| GGPO | MIT C++ SDK with the established save/load/advance shape, useful as a reference or fallback candidate. The shipped build/portability assumptions and an additional FFI surface need a meaningful advantage over GGRS before direct reuse. Reviewed tip activity was older than that of GGRS. [Source and license](https://github.com/pond3r/ggpo/tree/7ddadef8546a7d99ff0b3530c6056bc8ee4b9c0a) |
| Quinn / QUIC | Prototype first for authenticated direct LAN/host-routed play beside the in-process baseline where the deployment fits. Reliable streams for setup/control and QUIC datagrams for timely inputs, with TLS and explicit identity verification. Test MTU/datagram fallback, session pinning, both IP families, host-timing bounds, Android runtime and upgrade surface. QUIC does not itself provide internet rendezvous, ICE or TURN. MIT/Apache-2.0 declared. [Source](https://github.com/quinn-rs/quinn/tree/63bec6e62522f7f6356cf2a59ae74bb9b5f346e1) · [QUIC](https://www.rfc-editor.org/rfc/rfc9000) · [Datagrams](https://www.rfc-editor.org/rfc/rfc9221) |
| Matchbox / WebRTC | Prototype first for optional internet traversal if cross-NAT convenience is needed. Matchbox provides configurable reliable/unreliable WebRTC channels and a reusable signaling server. Inspect/apply privacy-safe ICE choices; its default STUN settings contact third-party infrastructure. Verify actual relay modes and credentials, restrict packet/channel queues, and bind signaling identity to WebRTC session authentication. Compare the smaller direct path and a lower-level maintained webrtc-rs stack only if more control is necessary. Review all resolved platform crypto/async dependencies and mobile build behavior. [Matchbox socket](https://github.com/johanhelsing/matchbox/blob/02ca84838c138ca1b15815780a1a6ded1f5df508/matchbox_socket/src/webrtc_socket/socket.rs) · [Server](https://github.com/johanhelsing/matchbox/tree/02ca84838c138ca1b15815780a1a6ded1f5df508/matchbox_server) · [webrtc-rs](https://github.com/webrtc-rs/webrtc/tree/20928618886b26b77c30a9c9d6bb1dbd7bd69eb8) |
| ICE/STUN/TURN and coturn | ICE coordinates candidate connectivity, STUN supplies public-mapping information, and TURN relays when direct paths fail. A disposable self-hosted coturn or comparable existing relay is an evaluation input. Test native WebRTC's actual relay options for restrictive networks, including TLS relaying where supported. Separately account for addressing, credentials, privacy and transit costs. [ICE](https://www.rfc-editor.org/rfc/rfc8445) · [STUN](https://www.rfc-editor.org/rfc/rfc8489) · [TURN](https://www.rfc-editor.org/rfc/rfc8656) · [Data channels](https://www.rfc-editor.org/rfc/rfc8831) · [coturn](https://github.com/coturn/coturn/tree/29a7779bf415b08231767404aeb08ec088ece24f) |

Compare at exact supported releases after reviewing maintenance, license terms
for all resolved features, advisories, reproducible builds, supported hosts,
dependency/permission footprint, resource bounds, test controls and ownership.
Record adopt, narrow, defer or reject. Current source activity and manifest
licenses are screening evidence. No new production dependency, protocol or
hosted service is selected by this audit. Skip a custom reliable UDP stack,
video streaming infrastructure and a server-side guest core for the initial
workstream. Revisit only if an existing bounded solution fails a material need.

## Original console communications

These are hardware, storage and service-preservation investigations under the
same M6 hardware expansion planning as 64DD and other peripherals. Modern
input synchronization contributes no emulation coverage here.

- **64DD Randnet** included a separate phone-line modem cartridge and the
  Randnet Disk browser/service. Preserve disk/IPL/RTC/PI integration, modem
  detection and guest-visible buffering, interrupts and timing separately
  from ISP dial-in, identity, content, browsing and community services.
  Prefer offline deterministic test endpoints. Inventory what documentation,
  media, modem dumps and server behavior can be studied or redistributed.
  [64DD catalog, manuals and Randnet Disk](https://64dd.org/games.html) ·
  [NUS-MDM-10 board reconstruction](https://github.com/RWeick/NUS-MDM-10/tree/0ff66cdf2618b1acbe4eda720a9782b313777587) ·
  [RandnetPi dial-up bridge](https://64dd.org/pi/) ·
  [64DD drive model comparator](https://github.com/ares-emulator/ares/tree/master/ares/n64/dd)
- **Mario Artist: Communication Kit** used Randnet to share creations and
  interact with the service. Preserve disk editing, local files and import/export
  apart from any optional recreation of remote responses. Check actual manual
  and authenticated observations before setting protocol requirements.
  [Communication Kit entry and manual](https://64dd.org/games.html) ·
  [Community partial service prototype](https://github.com/Psp9x64/Randnet/tree/cac06355b4136e5117fca6f6b431e4b22b564928)
- **Morita Shogi 64** used a cartridge-integrated modem and a Japanese
  dial-up multiplayer service. Treat this as its own cartridge interface,
  sharing investigation or test helpers only where observations match the
  Randnet device. Public secondary reports do not settle the register-level
  contract or whether the original service can be reconstructed.
  [Historical account](https://en.wikipedia.org/wiki/Morita_Shogi_64)
- **SharkWire Online** used an aftermarket modem cartridge and keyboard for a
  dial-up online portal. Investigate keyboard input, cartridge communication,
  guest timing and service behavior as distinct surfaces. Preserve public
  historical evidence and respect ownership before distributing firmware or
  service data. [Historical account](https://en.wikipedia.org/wiki/SharkWire_Online) ·
  [REF1356 board schematic](https://github.com/RWeick/REF1356-Datel-Sharkwire/blob/75cf7f8646d8c22a59179afdcdf60cada67539ea/REF1356.kicad_sch) ·
  [Homebrew probe source](https://github.com/Jhynjhiruu/sharkwire-libdragon/blob/73ecddd608afd58245d45b310a211664940df7d1/src/main.c)
- **Homebrew and communication accessories** include flashcart USB development
  links (for logging/data/loader workflows) and modern host-mediated interfaces.
  A VRU, Transfer Pak, link cable to another handheld, or a debug link needs
  its own guest device and timing evidence. Start with a local loopback or
  transcript fixture for any supported link and do not transparently bridge
  guest traffic onto the player's real network. [UNFLoader](https://github.com/buu342/N64-UNFLoader) ·
  [libdragon Joybus](https://github.com/n64brew/libdragon/tree/98154dafd5ac50e74ee09a5de1035d24a53f54f0/src/joybus)

M6-06 first records hardware ownership, probe evidence and a bounded
preservation disposition. Service schemas, modem details, hardware access,
rights and compatible synthetic fixtures remain open. Standalone rooms,
libretro netplay and the first beta have no dependency on this investigation.
