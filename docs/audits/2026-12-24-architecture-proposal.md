# An idealized architecture for Pinch64

Derived from the behavior specification in `docs/spec` (358 scenarios, 76 rules). It is a proposal: nothing here is built, measured or accepted.

**How to read the claims.** "Must" statements come from the specification. Everything else is a design choice of this document, and section 9 lists the choices that could reasonably go the other way. I had read the project's guides before writing this, so where it resembles the current code, that isn't independent confirmation of either.

## 1. The idea in one page

Most of the specification follows from five statements. The architecture gives each one a single owner.

1. **The console is a function.** Its result depends only on content, setup and input. So the machine has no clock, files, threads, network or GPU handle of its own.
2. **Apart from loading a state, everything that changes the guest arrives through one ordered stream.** Buttons, Pak swaps, cheats and restarts are entries in a *timeline*, one entry per video field. Local play, a movie, a script and a room differ only in who supplies the next entry.
3. **Progress is owned data with a history.** Each save medium has one writer, a known last version and a policy. A state, an undo or a rewind may be loaded only if progress hasn't moved since it was made.
4. **The host only decides when and how to show things.** Speed, sound, scaling, fullscreen and menus sit downstream of the machine and can't reach back into it.
5. **A result says what it proves.** Refusals, failures and test outcomes are typed values. "Nothing was compared" can't be turned into "pass".

The second statement does the most work:

| Feature | What it becomes |
| --- | --- |
| Pause | Stop asking for the next entry |
| Frame advance | Ask for one entry |
| Fast-forward and slow motion | Ask faster or slower |
| Movie recording and replay | Write the timeline, or read it back |
| Play from two computers | Both computers agree on each entry before using it |
| Lost connection | The next entry doesn't arrive, so the game stands still by itself |
| "Play on without them" | Switch to a local source with the missing controllers at rest |
| Driving a session from a test program | Another source |

## 2. Structure

Arrows point from a module to what it depends on. Nothing in the domain or the kernel depends on a surface, the application or an adapter. Those two layers define ports, and the adapters implement them.

```mermaid
flowchart TB
  subgraph S["Surfaces: one per way of using Pinch64"]
    desktop["desktop"]
    libretro["libretro"]
    tools["tools: CLI, GDB, control"]
    android["android"]
  end
  subgraph A["Application"]
    app["app: intents, screens, problems"]
  end
  subgraph D["Domain: rules, no I/O"]
    content["content"]
    hardware["hardware"]
    progress["progress"]
    states["states"]
    library["library"]
    room["room"]
    report["report"]
  end
  subgraph K["Kernel: deterministic"]
    session["session"]
    machine["machine"]
    vocab["vocab"]
  end
  subgraph P["Platform adapters"]
    engines["engines"]
    av["av"]
    store["store"]
    link["link"]
  end
  desktop --> app
  android --> app
  app --> D
  libretro --> D
  tools --> D
  D --> K
  P -. "implement ports of" .-> D
  P -. "implement ports of" .-> K
  S -. "choose and wire" .-> P
```

| Module | Owns | May use |
| --- | --- | --- |
| `vocab` | Small shared values: game identity, ports, media, one field of input, cheat set | nothing |
| `machine` | CPU, RSP, RDP, devices, save hardware, guest time, snapshots | `vocab` |
| `session` | The timeline, stepping, restart, observers | `vocab`, `machine` |
| `content` | Images, archives, patches and cheat files, all under limits | `vocab` |
| `hardware` | Resolving memory, ports and Paks from layered choices | `vocab` |
| `progress` | Save media, versions, scopes, imports, exports, end-of-game rules | `vocab` |
| `states` | Slots, undo, "Continue where you left off", and whether a load is allowed | `vocab`, `progress` |
| `library` | Recent games, games folder, favorites, pictures | `vocab`, `content` |
| `room` | Invitations, admission, agreeing on input, detecting a mismatch | `vocab`, `session`, `progress` |
| `report` | Diagnostics facts, test outcomes, evidence and the claims drawn from it | `vocab` |
| `app` | What the player asked for, what screen follows, which problems to show | the domain and `session` |
| `engines` | Faster ways to run the CPU, RSP and RDP | `vocab`, `machine` |
| `av` | Pacing, sound, picture, gamepads, rumble | `vocab` |
| `store` | Files: atomic replace, locks, history, chosen folders | `vocab`, `progress`, `states`, `library` |
| `link` | Encrypted connection and nearby discovery | `vocab`, `room` |
| `desktop` | Windows, dialogs, focus, accessibility, command line | `app` and all adapters |
| `libretro` | The libretro interface; the frontend keeps pacing and files | `session`, `content`, `hardware`, `progress`, `states`, `engines`, `store` |
| `tools` | Headless runs, cases, GDB stub, control endpoint | `session`, `content`, `hardware`, `progress`, `report`, `engines`, `av`, `store` |
| `android` | Touch, lifecycle and document picker | `app` and all adapters |
| `delivery` | Packages, manifest, site and a later updater; it isn't linked into the player | `report` |

Two consequences matter most:

- **Libretro skips `app` and `av`, and never writes the save file.** It uses `store` only for the separate write files of SD cards and disks. The frontend must own pacing and saves, so the kernel is synchronous and does no I/O. That constraint keeps it small for every other surface too.
- **The reference machine needs no compiler backend, GPU or UI.** Engines depend on the machine and never the reverse.

## 3. Kernel

### Contract

```rust
/// One video field of everything that may change the guest.
pub struct FieldInput {
    pub ports: [PortInput; 4],
    pub gameshark_held: bool,
    pub commands: Vec<GuestCommand>, // applied in order before the field runs
}

pub enum GuestCommand {
    Restart,
    SetPak { port: Port, pak: PakId },
    SetCheats(CheatSet),
}

/// Everything a run depends on besides its input. Two runs with equal seeds
/// and equal timelines are equal.
pub struct SessionSeed {
    pub game: GameId,
    pub hardware: HardwareConfig,
    pub media: Vec<(Medium, Revision)>,
    pub clock_start: GuestClock, // host time enters here once, never later
    pub build: BuildId,
}

pub trait InputSource {
    fn next(&mut self, field: FieldIndex) -> Supply;
}
pub enum Supply {
    Ready(FieldInput),
    Starved(Reason), // the session stands still; this is not an error
    Finished,
}

pub enum StepEnd {
    Field,
    NoField,                 // video is off and the step limit was reached
    Break(Address),          // an observer asked to stop
    Halted(UnsupportedWork), // never an invented result
}

pub trait Session {
    fn step(&mut self, input: &FieldInput, out: &mut dyn FieldSink) -> StepEnd;
    fn snapshot(&self) -> Snapshot;
    /// Validates everything first. On an error the live machine is untouched.
    fn restore(&mut self, snapshot: &Snapshot) -> Result<(), Refusal>;
}
```

### Rules

- **Host time enters once.** A cartridge clock starts from local time, which would otherwise break "same inputs, same machine". It is therefore part of the seed, is recorded in movies and is sent by the host of a room.
- **A snapshot is taken between steps and holds pending work:** DMA, save programming, interrupts, RDP state. Compiled code and GPU memory are caches. They are rebuilt and never saved.
- **Loading a state is the one change outside the stream.** It starts a new branch of the timeline from that snapshot, after `admit` in section 4 allows it. A room has no such action.
- **Outputs leave through `FieldSink`:** picture, sound, rumble and committed save bytes. The machine never learns whether anyone consumed them.
- **Observers get a read-only view.** GDB and achievement tools share it. A client that wants to write memory has no function to call.

### Engines

An engine speeds up work that the machine defines. It receives a bounded piece of work and returns either the exact result or "not mine", in which case the reference path runs it. It counts both kinds, so a report can name what really ran and a check can fail if no native work happened.

For graphics, keep two outputs apart:

- **Canonical raster:** what the guest can read back. It must match bit for bit between engines.
- **Presentation raster:** what the player sees. Higher resolution, texture packs and shaders change only this one, so they can't alter a save, a movie or a room.

## 4. Progress

This is where the specification is most demanding, so its rules are data rather than branches spread through the code.

### Scope and medium

A *scope* says whose progress it is. A *medium* says which file.

| Scope | Starts as | Used by |
| --- | --- | --- |
| `Plain(game)` | empty | Ordinary play. A patched game has its own `game`, because identity is the hash of the final image. |
| `Cheats(game)` | a copy of `Plain`, once | Any session opened with a cheat file |
| `Together(game, cheats?)` | the host's choice of start | Rooms, on the host only |

| Medium | Key | Writers | If it can't be written at the end | In "Copy saves…" |
| --- | --- | --- | --- | --- |
| Cartridge save | game | one owner | the game stays open | yes |
| Controller Pak | card number, shared by all games in `Plain`, or one game's own card | one owner | the game stays open | yes, if mounted |
| Game Boy save | Game Boy ROM hash | one owner | the game stays open; no "copy and end" | no |
| Cartridge clock | game | one owner | warn, then end | no |
| State slot | game and slot | last writer wins | it lasts until the end | no |

A card is its own object and not a part of a game. "One card in two ports", "another window uses the card" and "restore a card for every game on it" then stop being special cases.

### Publishing a save

```mermaid
sequenceDiagram
  participant M as machine
  participant P as progress
  participant S as store
  participant A as app
  M->>P: committed bytes, new revision
  P->>S: publish(owner, expected old version, bytes)
  S->>S: stage, flush, keep old version, replace
  alt written
    S-->>P: new version
  else changed by another program, disk full, no access, unconfirmed
    S-->>P: typed failure, old file complete
    P->>A: problem with file and advice
    Note over P,A: the bytes stay in memory and ending is held back
  end
```

`store` compares the file with the version it last saw before replacing it. A change by another program is a conflict and never an overwrite.

### Two decisions as pure functions

```rust
pub enum EndDecision {
    EndNow,
    AskFirst(UnfinishedWrite),       // the cartridge is still programming
    HoldOpen { retry: bool, copy: bool }, // progress isn't safe yet
}
pub fn decide_end(unpublished: &[(Medium, Failure)], programming: bool) -> EndDecision {
    let blocks = |m: &Medium| !matches!(m, Medium::Clock(_) | Medium::State(..));
    let game_boy = |m: &Medium| matches!(m, Medium::GameBoy(_));
    if unpublished.iter().any(|(m, _)| blocks(m)) {
        let copy = !unpublished.iter().any(|(m, _)| game_boy(m));
        EndDecision::HoldOpen { retry: true, copy }
    } else if programming {
        EndDecision::AskFirst(UnfinishedWrite)
    } else {
        EndDecision::EndNow
    }
}

/// Recorded with every state, undo point, rewind point and ending.
#[derive(PartialEq)]
pub struct Binding {
    pub build: BuildId,
    pub game: GameId,
    pub hardware: HardwareConfig, // memory, EEPROM mode and the Paks inserted now
    pub cheats: CheatSetId,
    pub media: Vec<(Medium, Revision)>, // the media that count as progress
}
pub fn admit(saved: &Binding, live: &Binding) -> Result<(), Vec<Refusal>> {
    let mut why = Vec::new();
    if saved.build != live.build { why.push(Refusal::OtherBuild) }
    if saved.game != live.game { why.push(Refusal::OtherGame) }
    if saved.hardware != live.hardware { why.push(Refusal::OtherHardware) }
    if saved.cheats != live.cheats { why.push(Refusal::OtherCheats) }
    if saved.media != live.media { why.push(Refusal::NewerProgress) }
    if why.is_empty() { Ok(()) } else { Err(why) }
}
```

`admit` serves quick load, undo, "Continue where you left off", libretro states and rewind. The rule "undo ends when the game saves" needs no code of its own, because the save changes the revision. Each surface says which media count as progress: libretro, for example, includes a running cartridge clock. Its "allow rollback" is the one option that drops the progress check.

## 5. Opening a game

Opening is a pipeline of pure steps with one budget for bytes, entries and time. Any step can be cancelled, and nothing is written before the last one.

```text
bytes -> container -> normalized image -> patches -> GameId
      -> hardware (layers) -> media (scope, ownership, size check) -> SessionSeed -> session
```

- **Parsers get bytes and a budget, never a path.** An archive entry named `../../outside.z64` is only a label.
- **Identity comes after normalization and patching.** Byte order, ZIP or 7z, and file name can't split or mix progress.
- **Hardware is a fold over layers:** built-in, recommendation for this exact game, profile, game, window, and then what the game itself declares. The closest choice wins, and each result records which layer supplied it, so "Auto" can be explained. Libretro supplies its own layers to the same function.
- **Recommendations are a visible data table keyed by exact hash.** They choose accessories only. They can't change how the machine behaves, which keeps "no silent fixes for single games" true.

## 6. Application and surfaces

`app` is a state machine: `update(model, event) -> (model, effects)`. It holds no window, file or thread.

- **Intents.** Key, gamepad button, menu item, command line and test client all become the same `Intent`. What works from the keyboard can then be offered to a gamepad without a second implementation.
- **Capabilities.** One table says which actions a session allows. A room allows no states, frame advance, speed change or GameShark button. A stopped game allows ending and copying, not restarting. Menus, hotkeys and shortcuts all ask this table.
- **Problems.** Each failure has a code, its facts, the actions that help and a place for focus. The text shown, the text spoken and any translation come from one catalog, so they can't disagree.
- **Input routing.** Input belongs to the game or to a menu, never to both. A change of owner releases everything held and ignores buttons until they are pressed again. That one rule covers menu leaks, focus loss and a lost gamepad.
- **Reports.** A diagnostics report is built from a closed list of fact types. No type exists for a game name, a path or save contents, so leaving them out doesn't depend on a filter.

## 7. Running it

```mermaid
flowchart LR
  ui["UI lane<br/>app, window, dialogs"]
  run["Session lane<br/>source, machine, pacing"]
  io["I/O lane<br/>saves, archives, folder checks"]
  net["Network lane<br/>only while a room is open"]
  dev["Device callbacks<br/>sound, display"]
  ui -- "intents" --> run
  run -- "latest status" --> ui
  run -- "save bytes" --> io
  io -- "written or problem" --> run
  net -- "remote input" --> run
  run -- "local input, digests" --> net
  run -- "bounded sound queue" --> dev
  run -- "latest picture" --> dev
```

- **The session lane never waits for the UI, disk or network.** It reads what has arrived and otherwise stands still or goes on.
- **Every queue has a bound and a rule for being full.** Sound holds 250 ms and drops the oldest. Pictures and status keep only the latest. Save bytes are never dropped: newer bytes of the same medium replace older unwritten ones.
- **Pacing is a separate policy** that decides when to step. It repays lag up to 16 periods or 267 ms, whichever is shorter, and restarts its schedule beyond that. Libretro doesn't use it.
- **Closing is ordered:** stop the source, publish, wait for the I/O lane, release ownership, close devices.
- **The lanes exchange messages only.** The session lane could therefore move into its own process later, if driver crashes make that worthwhile.

### Rooms

A room is an `InputSource` plus an admission protocol. Each computer sends its own controllers for a field a few fields ahead, and a step runs once all of them are known. Menu, resume and restart travel in the same stream, so they happen at the same point on both sides.

Both sides compare machine digests at intervals. A difference stops both at an agreed field. Terms that are checked before the start are the same `SessionSeed`: game, patch, build, hardware, clock and starting progress.

## 8. How it extends

Extensions are compiled in and registered in one list. There is no plugin interface for third-party binaries: it would weaken determinism, safety and reproducible packages, and no scenario asks for it.

| Change | What you add | What stays untouched |
| --- | --- | --- |
| New controller or Pak | A device in `machine`, a `PakId`, a menu entry | `session`, `progress`, rooms, movies |
| Save format of another emulator | A codec in `progress` | `store`, review screens |
| Archive format | A reader in `content` | Everything after normalization |
| Faster CPU or RSP | An engine | The machine and every surface |
| Higher resolution, shaders, texture packs | A presentation stage in `av` | The guest, saves, rooms |
| Widescreen or frame-rate patch | A content transform, with its own scope by default | The machine |
| 64DD, SD card | A medium that writes to an overlay and never to the image | Publishing rules |
| Android | A surface and platform adapters | Domain and kernel |
| Another language | A catalog | Code |
| Spectators | A source that receives the agreed timeline | The machine |
| Late join, resync, rejoin after a crash | A snapshot plus the timeline since then | Only once snapshots are safe to accept from others (section 9) |
| Updater | A separate program that runs after every session has ended | The player |

### Checks that keep it that way

These belong in automated checks, because diagrams don't stop drift.

1. The dependency table in section 2 is enforced by the build.
2. `machine` and `session` can't name a clock, file, socket, thread or random source.
3. The same seed and timeline give the same digests in one run, in slices, in fast-forward and after a restore at any field.
4. Every engine is compared with the reference path, and a run without native work fails.
5. `store` is tested with a failure at each step of a publish. The old version must survive each one.
6. Every parser is fuzzed under its budget.
7. Every pair of session kind and action has an entry in the capability table.
8. Every rule in the specification has an owner, as in the appendix.

## 9. Decisions that could go the other way

| Decision | Alternative | Why this one | Reconsider when |
| --- | --- | --- | --- |
| Rooms wait for input with a fixed delay | Predict input and roll back | The specification promises a fixed, visible delay. Rollback needs several fields re-run within one, and the full-speed target isn't shown to be met yet. | Full speed has ample headroom |
| Saves are plain files, one per medium | One database per profile | Players must be able to copy, find and restore files by hand, and other programs may change them | Never, while those scenarios stand |
| Media are written separately | One atomic write for several media | Plain files can't be replaced together. The cost is real: a Game Boy transfer can be half saved, as the specification admits. | A journal is judged worth its complexity |
| Threads in one process | The session in its own process | Simpler picture sharing and lower input delay | Driver or native-code crashes are common |
| A state fits one exact build | Versioned states that migrate | The specification refuses states from other cores, and a wrong migration would corrupt silently | Updates often cost players their states |
| A software reference for graphics is optional | Require it | It would give an independent check and remove the need for Vulkan, but it is a large piece of work | GPU results need an oracle |

### What deriving this showed about the specification

1. **Save states are trusted today, and planned room features need that to change.** Late join, resync and rejoin all accept a snapshot from another computer. A decoder that treats snapshots as hostile input is a precondition for them. It would also retire the warning that a state from somebody else can crash Pinch64.
2. **A replay depends on inputs that a player must remember to supply.** The specification requires the same starting save, Paks, memory and rendering options. Storing the seed's digests in the movie would turn a silent mismatch into a clear refusal.
3. **Three questions have no answer in the scenarios:**
   - On the desktop, may a state load after cheats were switched during the game? Libretro refuses it, and this design does so everywhere.
   - On the desktop, does a newer Game Boy save block an older state?
   - In a room, whose clock starts the cartridge clock? This design uses the host's.
4. **There are no numeric budgets** for start time, input delay, stutter or memory. The lanes and queues follow from the behavior, but nothing here shows that the design would be fast enough.

## 10. Order of construction

Each step gives something that runs and tests the riskiest assumption left.

1. **Kernel with the reference machine** and a headless runner. Proves determinism, snapshots and typed halts.
2. **Content and progress** with the publish path and its failure tests. Proves that saves survive.
3. **Libretro.** The smallest real surface, and it proves that the kernel needs no app, pacing or files.
4. **Engines,** compared against step 1. This is the main performance risk, so measure here before building more on top.
5. **Desktop:** `app`, `av`, `hardware`, `library`, then states.
6. **Rooms.** A new source and admission protocol. If this step needs changes in `machine`, the timeline was drawn wrong.
7. **Delivery and evidence,** then the planned extensions in section 8.

## Appendix: every rule and its owner

One row per rule in `docs/spec`. The first module owns the decision, and the others take part.

### controls

| Rule | Owner | How |
| --- | --- | --- |
| Defaults work without setup | `desktop`, `app` | Key and shortcut maps turn events into intents |
| Controls can be changed and saved | `app`, `store` | Swap or refuse as a pure edit of the map, then save |
| Each gamepad belongs to a port | `av`, `app` | A device-to-port table, separate from Paks and bindings |
| A lost gamepad does not cost the game | `app` | A lost device is an input-routing change plus a pause intent |
| Input goes either to the game or to a menu | `app` | One input owner; held input is released on every change |

### developer-tools

| Rule | Owner | How |
| --- | --- | --- |
| A diagnostic case has one explicit outcome | `report`, `tools` | Closed outcome type; no conversion from "not compared" to "pass" |
| Cartridge commands read their inputs and never change them | `tools`, `session` | Read-only inputs, a seed and a timeline; engine counters gate success |
| A debugger does not disturb the guest | `tools`, `session` | Read-only observer; stops don't alter guest time |
| The SDL diagnostic can be driven by a program | `tools`, `session` | The control client is an `InputSource`; loopback only |
| Android is a diagnostic so far | `android` | A surface over the same `app`; claims need device evidence |

### guest-machine

| Rule | Owner | How |
| --- | --- | --- |
| Cartridges boot with their own boot code | `machine`, `content` | Boot-code check selects the chip; otherwise a refusal |
| The same inputs give the same machine | `machine`, `session` | Seed plus timeline; engines are compared accelerators |
| A snapshot holds the whole machine | `machine`, `session` | Snapshot holds pending work; restore validates first |
| Save hardware behaves like hardware | `machine` | Save chips are timed devices |
| Unknown behavior is not made up | `machine` | `Halted` is a step result |

### hardware-setup

| Rule | Owner | How |
| --- | --- | --- |
| Auto works offline and is explained | `hardware` | Layers with a recorded origin; exact-hash table |
| The closest choice wins | `hardware`, `store` | Fold over layers; frozen in the seed at start |
| Look before the game runs | `app`, `session` | A session that is open but not yet stepped |
| Paks change during play as on a console | `session`, `progress` | `SetPak` in the timeline; one owner per card |
| A Transfer Pak holds a Game Boy cartridge | `progress`, `content` | A Game Boy save is a medium of its own |

### home-library

| Rule | Owner | How |
| --- | --- | --- |
| Recent games lists what really started | `library` | Entry added by the "session started" event only |
| A games folder is read and never changed | `library`, `store` | Bounded, read-only walk on the I/O lane |
| Favorites and pictures follow the game's content | `library` | Keyed by game identity; pictures are parsed under limits |

### launch-and-profile

| Rule | Owner | How |
| --- | --- | --- |
| One profile holds saves, cards, history and settings | `store` | One root folder chosen at start and passed in |
| Portable mode keeps the profile beside the application | `store`, `desktop` | Another way to choose the root; paths inside it stay relative |
| The command line is checked before anything opens | `desktop` | Parse and validate before any window or file |
| The window returns to the way it was left | `desktop`, `store` | Window placement is surface state |

### launcher-integration

| Rule | Owner | How |
| --- | --- | --- |
| The exit status says how the game went | `app`, `desktop` | Exit status derived from how the session ended |
| Fullscreen belongs to the launched game | `desktop` | Applied by the "session started" event |
| ES-DE can use Pinch64 | `desktop` | Command-line contract only; no special code |

### libretro

| Rule | Owner | How |
| --- | --- | --- |
| The frontend finds and loads the core | `libretro`, `content` | Same content pipeline; refusals go to the log |
| The frontend owns pacing, presentation and files | `libretro`, `session` | One `step` per `retro_run`; no pacing |
| Progress lives in the frontend's save file | `states`, `progress` | `admit` over frontend memory; a codec for the shared layout |
| Core options choose hardware | `hardware`, `libretro` | Core options are another set of layers |
| Subsystems add cartridges, disks and cards | `libretro`, `machine` | Extra media with overlays instead of image writes |
| External tools can read memory | `session` | The read-only observer |

### open-content

| Rule | Owner | How |
| --- | --- | --- |
| Every supported way in leads to the same game | `content` | Normalize, patch, hash |
| Archives open without being unpacked first | `content` | Entries are labels and bytes, never paths |
| Opening is bounded and can be cancelled | `content`, `app` | One budget and one cancel flag for the pipeline; ownership checked last |
| No console firmware is needed for a cartridge | `machine` | Modeled handoff to the cartridge's own boot code |

### packages-and-site

| Rule | Owner | How |
| --- | --- | --- |
| A package is complete and reproducible | `delivery` | Manifest and reproducible build; mismatches stop assembly |
| The site shows evidence with its limits | `report`, `delivery` | Labels computed from recorded evidence, with its limits |

### patches-and-cheats

| Rule | Owner | How |
| --- | --- | --- |
| A patch is applied in memory to its exact base | `content` | Exact base check, then a new identity |
| Cheats are chosen from a file and act on their own copy of the saves | `content`, `progress`, `session` | `Cheats` scope; `SetCheats` in the timeline |

### planned

| Rule | Owner | How |
| --- | --- | --- |
| Updates stay under the player's control | `delivery` | Separate updater, after sessions end |
| Visual options never change the baseline by themselves | `av`, `engines` | Presentation raster only; patches are content transforms with a scope |
| Games together may grow | `room`, `states` | Snapshot plus timeline; needs a decoder for hostile snapshots |
| Achievements and other platforms need their own evidence | `android`, `session` | New surface; read-only observer for achievements |
| Some proposals are outside the product | `report` | Recorded as boundaries; no module provides them |

### problem-reporting

| Rule | Owner | How |
| --- | --- | --- |
| The report holds only what I reviewed | `report`, `app` | Closed fact types; saved bytes equal reviewed bytes |
| A failure leaves the player usable | `app`, `av` | Typed problems; devices can fail without ending a session |

### progress

| Rule | Owner | How |
| --- | --- | --- |
| The game's own saves are kept without a menu | `progress`, `store` | Publish with owner, expected version and history |
| A save problem is shown, and the game stays open | `progress`, `app` | `decide_end` and a typed failure with advice |
| Copies and exports leave the profile alone | `progress`, `store` | Codecs write to a new folder and touch nothing else |
| Imports are reviewed before anything is replaced | `progress`, `app` | Review binds to exact versions, so a stale confirmation fails |

### quality-requirements

| Rule | Owner | How |
| --- | --- | --- |
| Performance | `engines`, `av` | Pacing policy, bounded queues, measured per release |
| Reliability | `store`, `progress` | Failure-tested publish; ordered close |
| Security | `content`, `room`, `store` | Budgets before allocation; no path from outside data |
| Privacy and cost | `store`, `link`, `report` | `link` starts only with a room; no other network code |
| Accessibility and language | `desktop`, `app` | Intents from any device; one message catalog |
| Portability and maintainability | `machine`, `report` | Dependency rule; reports name the engine that ran |
| Evidence | `report` | A result without a comparison leaves the claim open |

### rooms

| Rule | Owner | How |
| --- | --- | --- |
| The host decides who comes in | `room`, `link` | Admission by code or invitation, with a limit on requests |
| Each player has a port | `room`, `app` | Port assignment is part of the agreed terms |
| The host keeps progress apart from everybody's own saves | `progress`, `room` | `Together` scope on the host only |
| Both computers run the same game in step | `room`, `session` | Agreed timeline, capability table, digests |
| A lost connection is a pause, not an end | `room`, `session` | `Starved` until input returns, or a switch of source |
| Hosting over the internet is a deliberate choice | `room`, `app` | Address checks as pure functions; no other server |

### save-states

| Rule | Owner | How |
| --- | --- | --- |
| Five slots per game | `states`, `store` | Slots per game; last writer wins |
| A load never undoes newer progress or changes hardware | `states` | `admit` over a recorded binding |
| Continue where you left off | `states` | An ending is a state with its own retention rule |
| Quick keys don't act at the wrong time | `app` | Capability table |

### speed-and-display

| Rule | Owner | How |
| --- | --- | --- |
| Speed controls change host time only | `av` | Pacing policy; the timeline is unchanged |
| Frame advance moves one video field at a time | `app`, `session` | Request one entry at a time |
| Picture choices never change the game | `av` | Presentation settings can't reach the machine |
| Screenshots keep the game picture | `av`, `store` | Taken from the canonical picture; never replaces a file |

`journeys` has no rules of its own. Its scenarios cross the modules above and suit end-to-end checks on an installed package.
