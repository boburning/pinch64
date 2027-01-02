# Desktop player service

For playing, importing or copying progress, see the
[desktop player guide](../pinch64-slint/README.md). This reference covers
the shared Rust service, files it writes and observations the desktop
report can support. Keep profiles local. Use a new, isolated profile and
authored inputs to reproduce a problem.

## Verify a solo movie

The [solo recorder](src/player/movie.rs) uses the shared movie v2 format.
It binds the normalized game, launch hardware, clock, engine timing,
renderer scale and core schema. It samples all four ports after button
repeats and waits for drawing and readback before recording each digest.
The verifier compares guest PCM before mixing and every new picture,
including during fast-forward. The worker holds at most 18,000 requests
and writes at most 9 MiB of movie text. Starting media are separate.
An N64 Mouse replaces its controller. Recording samples held A/B and
relative motion once per request, limiting each axis to −128 through 127
before sending the same sample to the guest and the v2 script. Desktop
playback requires the same mouse port. Only practice takes live input,
after both buttons are up. The headless verifier uses the recorded port.
A voice unit replaces its controller. The worker records accepted words
before their field requests. Desktop playback needs the same voice port
and uses the movie’s speech in isolation. The headless verifier reads the
port and speech from the movie.
For each Transfer Pak use `--transfer-pak N=GAME.gb` with the original
Game Boy image, or `--transfer-pak N=none` for an empty Pak (N = 1–4).
If the start names `gbsave`, add `--game-boy-save N=portN.sav` using
the numbered folder’s copy. The recording binds both files by SHA-256.
It keeps the timer fraction in the start line and the last latched reading
in the copy. The copy can also hold RAM that survives a restart on a
cartridge without a battery. Never substitute a live save.

Desktop playback requires the exact core fingerprint. For an older movie
from another build, the headless verifier reports the core difference and
checks every request. Prefer the verifier from the same revision. For a Fast run with
8 MiB of memory, standard resolution, a save and a Controller Pak in port 1,
use the files in the numbered movie folder. Supply the same game separately.

```sh
pinch64 cartridge run --movie input.movie --render --fast --expansion-pak \
  --save start.sav --controller-pak port1.mpk --format json GAME.z64
```

Follow the movie header. Omit `--fast` for Exact, add `--render-scale 2`
for `render 2` and use `--expansion-pak` and `--buffered-eeprom` only when
named on the start line. For `console CHIP TV`, add `--save-chip CHIP --tv TV`.
A manual chip’s movie copy includes a chip tag. Leave it in place and use
the movie’s own file. Omit absent media. Use `--port-controller-pak 2=port2.mpk`
for a card on port 2, likewise for 3 and 4. Use `--rumble-pak` for port 1
or `--port-rumble-pak 4` for port 4. No output save options are needed.
Check for `movie.result` equal to `complete` and a matching final digest.
See [Movies](../../docs/TESTING.md#movies) for compatibility and divergence.

On Linux with Vulkan and SDL build inputs, run the authored SRAM and
controller probe through the recording and playback worker and a separate
verifier process. Run the test with both `PINCH64_ENGINE=fast` and
`PINCH64_ENGINE=accurate`. It checks the first altered input, rejected opens,
pause and stop, and ordinary progress after returning. It also records the
same inputs headless and plays that file in the worker. Match the player’s
core features (below for Linux x86-64).
Use the same isolated Cargo target directory for both commands.

```sh
cargo build --locked --profile test -p pinch64-headless --features rdp,native-rsp,compiled-cpu --bin pinch64
PINCH64_MOVIE_VERIFIER="${CARGO_TARGET_DIR:-target}/debug/pinch64" \
  cargo test --locked -p pinch64-player --lib solo_movies -- --ignored --nocapture
```

[Playback](src/player/movie/playback.rs) keeps the active session paused.
The second session owns its renderer and mixer. It reads the mounted image
and bounded movie files and has no progress or state writers. The worker
compares each request with the [same verifier](../pinch64-host/src/movie/verify.rs)
as the CLI before presenting it. A separate picture handoff leaves the
paused game’s last readback available when control returns.

During playback, `Observation::movie_position` counts matched requests and
total trace rows, independently of fields or pictures. `Action::Advance`
holds, then steps one request per press. Fast-forward honors the ordinary
limit but never suppresses rendering or trace checks. Both controls mute
device audio after checking guest PCM. Pause clears the hold and speed.
Movie shortcuts and queued steps expire with playback.

While paused with a checked, unfinished prefix, `Action::Practice` forks
a disposable third session from a snapshot of the frozen movie. Each retry
drops the previous fork first. Only the movie retains its verifier, script,
speech cursor and last scanout. Attempts take live controllers after release
and publish pictures only. They have no progress bindings, history or audio
output. `Observation::practicing` distinguishes attempts within Watching.
On failure the checked movie stays paused. `Action::ReturnToMovie` discards
a paused attempt and continues the original verification. The ignored
`solo_movies` tests also exercise repeated SRAM writes and guest controller
reads across a simulated failure, retry, return and stop.

## Who owns a request

[Player](src/player.rs) accepts commands and publishes observations.
The desktop thread services SDL input, audio device events and changes
to controller assignments. The [Slint adapter](../pinch64-slint/src/app.rs)
owns window events, control focus, chooser results and presentation.
The session worker owns the cartridge machine, render requests, progress
and guest audio conversion. The SDL callback consumes the bounded audio
queue. It can run while the worker or window is stalled.

In play, alone or in a room, one
[picture reader](src/player/readback.rs) waits for the renderer
and wakes the desktop when pixels arrive. The handoff holds one picture
being read or ready to show, plus the latest waiting picture.
While the desktop is busy, new fields replace only the waiting work.
Taking the completed picture lets the reader start on the latest one.
`Frame::field` identifies the delivered picture in the observed
session and timeline. `Revision::field` counts guest fields, which can be
ahead of it. A skipped picture leaves the screen alone. A dark field clears
it. End, restart and state load retire old results. Rewind keeps the last
shown picture until the earlier point draws.

Pause, End and close can be requested during readback. The renderer must
still finish using guest memory before it can be reused or released.
Shutdown joins both threads without waiting for the desktop to show a
picture.

Use the current phase and pending operation together. A request can be
accepted while its result is still pending. A queued action, the latest
displayed field and a completed write are different observations. Keep
the command and its answer tied to the same operation. When the user
selects a different file, a response to an earlier review cannot approve
the new pair. Check the response before retiring the current question.
Recheck content before publication. The [recovery code](src/progress.rs)
also has to handle a change outside the application during review.

A positional launch can start preparing a cartridge before the window
requests its first redraw. In that case `open_as_chosen` with `startup` keeps
the operation in `Opening` after preparation. The adapter calls `window_ready`
on the first redraw request. Cancellation and shutdown also release the
wait. If no redraw arrives, the worker times out this wait after three
seconds. The prepared session can hold its save locks while waiting.
The UI can still read the observation and cancel. The worker checks for
cancellation again before publishing the session. If preparation has
already created a dedicated card and its owner record, canceling leaves
both files in place.

The startup wait precedes the first paced step. Measure launch time
separately from `worker_pacing`. Drops, picker requests and paused starts
proceed without waiting for a redraw.

At a pause, inspect the last published result. A pause can leave
programming in progress on the cartridge. Ending or restarting can lose
that unfinished write. A save state can carry pending operations.
A load that would change protected save data, an accepted write or the
mounted Pak configuration can be refused. Keep both the live game and
the state available after a refusal. A successful restart or load starts
a new execution timeline inside the open session.

On its dedicated Controller Pak, [Free64Doom v0.23](../../docs/HARDWARE_RESEARCH.md#free64doom-v023)
can leave a valid empty directory during a save. After a change without
the expected note, Restart returns `RestartPakBusy` and stays paused.
Resume to let the game finish. The note can be used as soon as the card
passes the restart checks. A deletion can settle after 300 unchanged
guest requests with that card mounted. This guard leaves numbered cards,
storage retries, history and ending the game unchanged.

`Action::CaptureState` is also accepted during play without a frame
advance hold, for a quick save. The worker captures between steps and
keeps playing on a fresh schedule, so the capture time is neither a
catch-up burst nor part of the paced run. Gamepad ports, speed chords
and rumble stay live while the capture is pending. A result reported
during play is cleared when play ends, by a pause, halt or failed
return. Loads still need a pause. `Observation::pak_run` reports play
that pauses itself at a Pak change, which takes no quick action.
On the primary gamepad during play, the quick save, quick load and
screenshot shortcuts (by default the right bumper, left bumper and top face
button, Y on Xbox-style pads) pressed while Back is held report
`MenuCommand::QuickSave`, `MenuCommand::QuickLoad` and
`MenuCommand::Screenshot` instead of reaching the game, under the same
rules as the speed shortcuts in
[Fast-forward and slow motion](#fast-forward-and-slow-motion).

`screenshot::save` writes the picture it is given (in the Slint player,
the game picture last shown), at
the guest's own size without alpha, with whole lines or columns repeated
to the shown 4:3 shape, or stretched to 16:9 if the game drew it with a wider
view, as a PNG named
`<game> <local date and time>.png`. It never replaces a file: a name taken
in the same second gets a number.

### Rooms

`Player::open_room` hosts or joins a
[room](../../docs/MULTIPLAYER.md#rooms-with-more-computers) for two to four
computers and plays the game in it, all with the same BPS patch if they name one and with the
host's cheats. The Slint player calls it for
[Play with another player](../pinch64-slint/README.md#play-with-another-player).
The open stays in
`Opening` until every guest named in the host's plan (`RoomSeat::Guest`) is
there with the same machine. `RoomView::guests` and `seated` say how many. Meanwhile
`Observation::room` has the host's invitation, which admits its bearer, so
keep it out of reports and logs, and the reason why the last guest was
turned away. `cancel_open` gives up either side.

With `RoomPlan::Host { nearby: true, .. }`, players on the local network
can find the room with `RoomSearch` and ask to come in with
`RoomPlan::Knock`. `RoomView::knock` then has the same code on both sides.
Show it to both players, and pass the host's answer to
`Player::answer_knock` with the code that its player saw; an answer to
another code does nothing. A guest can be let in at once, so keep its code
in sight in play, and never knock again without its player asking.
`RoomView::nearby` turns false once the host takes no more of them. The
invitation works all along.

With `RoomPlan::Host { internet: Some(..), .. }`, the room takes the port that
the player chose, and the invitation also names the address that a router sends
on to it. `RoomProblem::Port` says that this computer can't use the port. Leave
`nearby` off then: a router can make strangers look like local computers.

`Problem::Room` says why there was no room, and the error log names every
difference between the players.

With `fit_delay`, the host measures the link to the guest first and takes a
longer `delay` if the link needs one. `RoomView::delay` has it in play, and
`RoomView::round_trip` about how long the link takes now. `RoomView::slow` is
there while the game keeps less than 95% of its speed over two seconds of play,
with the cause as far as the two players can tell. A pause keeps the last one.

A room starts the game with the memory and clock that every computer gives
it. With a `RoomProgress`, controller 1 has a Controller Pak if the game has
no save on its cartridge or is known to need one, and the host keeps the
progress on both in its profile, apart from that of play alone. The host
chooses what the game starts from: the last room, a copy of the save of play
alone, or the beginning. A Pak comes from the last room or is new, never from
play alone. No other controller has a Pak, and without a `RoomProgress` none
does. `RoomView::save` says whether that was any progress, and
`RoomView::unkept` that some can't be written. A `Return` first writes what is
agreed on. If that fails, the room stays open and paused, and
`RoomView::refused_ends` counts it. If only the write as the room closes fails,
the phase is `Interrupted` instead of paused, without a problem. With
`discard_programming`, which here means that this player gives that progress
up, it ends anyway. A room never writes the progress of play alone, and a guest
keeps nothing.

Where `RoomView::keeps` is set, which is only on the host,
`Action::CopyTogether` copies the progress that both machines agree on into a
new folder. It is accepted in play, in a pause, in a wait and after a stop,
and refused while another copy runs. `RoomView::copy` says how it went.

Otherwise only `Action::Return`, `Pause`, `Resume` and `Restart` are accepted
in play. Frame
advance, save states, cheats and Pak changes would part the two machines
and are refused. Fast-forward, slow motion, rewind and the GameShark button do
nothing. This player's controllers, from the first on, play its ports in
order. `Player::set_room_menu` lets the primary gamepad move through a menu
shown over the running game.

`Pause` and `Resume` act for both players and leave nothing pending: the
phase becomes `Paused` for both after the same request, soon after either
asked, and `RoomView::paused` says who did. While the other player can't be
heard it does not come, and `Resume` takes it back. A player who gets to a
pause that is already over plays on, and `RoomView::pauses` counts it. A
lost gamepad pauses as in any game.
Gamepads move and reconnect while a room is paused as in any
paused game. Each player's window draws with its own profile's settings, a
game's own included, but always at the original resolution. The changes of
these settings (`change_display` and the `*_own_display` calls) and of text
size and window appearance work while the room is paused for this player alone. Like in any game they
leave `SavingSettings` pending until `edit_result` is observed, and they are
still saved if the game goes on, waits or stops meanwhile. Every other change of
the settings is refused.

`Restart` works in play and while paused, and also acts for both: it goes on
from a pause, and after the same request a moment later both machines start
again. `RoomView::restarts` counts them and `restarted` says who asked. It
does not come while a game known to need its Controller Pak writes to it: both
play on, and `RoomView::refused_restarts` counts that.

If the two machines are ever no longer the same, both players stop at the
same request with `Phase::Interrupted` and
`Problem::Room(RoomProblem::Parted)`. Nothing can bring them together
again, so the game can only be ended. If only one of them halts, its player
sees a stopped game. The other one stops as above if an earlier check already
differed, and otherwise sees a player who left.

[The worker](src/player/room.rs) runs requests at the guest's own pace. A
wait for the other player's controllers is repaid like any other lag.
`RoomView::waiting` reports a wait of a quarter second or more, with
`RoomView::behind` if the other player is known to have all it needs, and
`RoomView::departed` that nobody else is left. `RoomView::gone_ports` names the
ports of players who are gone. The game goes on with their controllers at rest.
`RoomView::away` reports a cut link of this player's.
The game stands still until the link is back, however long that takes, or
until `Action::GoOnAlone` gives the player at its other end up. At the host,
`RoomView::silent_ports` names guests whose link is there but who have kept the
game waiting for 5 seconds, and the same action gives them up. In a room with
several guests, `RoomView::away_ports` tells everybody whose link it is, and
only that guest and the host can go on. A guest there never sees
`RoomView::behind`, because its host can itself wait for another one.

## Local profile

Use the SHA-256 of the normalized cartridge image as the game key.
Different paths and ZIP entries can lead to the same game. The short hint
in a ZIP label describes the member as stored. Never use it to pick a
progress file. A game opened with a BPS patch (`Player::open_with`), or
given a save with one (`Player::import_save`), uses the digest of the
patched image for everything below. Opening it also reports the original's
as `Observation::source_digest`. A game opened with cheats
(`Player::open_with`) keeps the files that hold progress in a folder of
its own, also after `Player::change_cheats` turns them all off. See
[content loading](../pinch64-host/src/content.rs), [profile
handling](src/settings.rs) and [save ownership](src/progress.rs).

While a solo game is paused, call `Player::set_console` and wait for
`Observation::edit_result`. `Observation::console` shows the requested
settings. End and reopen the game to use them. Restart keeps
`Observation::active_console`, the mounted cartridge save and the current
TV standard. Both choices default to Auto. The player applies them before
choosing accessories or opening progress, without changing the game bytes.
A damaged console file blocks opening to protect progress. Keep that file
aside before reopening with Auto.

Each manual save chip has its own save, even if two chips have the same
capacity. Selecting a chip for the first time starts with blank progress
unless you import a save for it. The player adds `-<chip>` immediately
before `.sav`, including for rooms, cheats and recovery copies.
For example, `<digest>-eeprom4k.sav` holds the 512-byte EEPROM. Switching back to Auto selects the original
file. Changing TV alone keeps the same save. Controller Paks and clocks
keep their existing names. Continue, state loads, room peers and movie
playback require the recorded console choices, even when Auto would
select the same hardware.

| Relative path | Meaning |
| --- | --- |
| `console-<digest>.bin` | Save chip and TV settings for this game. The record contains `P64CON`, version byte 1, the 32-byte digest and one byte each for the save chip and TV choice. |
| `saves/<digest>.sav` or `saves/<digest>-<chip>.sav` | Cartridge progress for the automatic or selected save board. The expected length depends on the board. |
| `saves/<digest>.rtc` | A separate 32-byte cartridge clock record on boards with a Joybus clock. |
| `paks/controller-1.mpk` through `controller-4.mpk` | Numbered 32 KiB cards. A card can contain notes from several games. |
| `paks/<digest>.mpk` and its owner record | A game's own card, which Auto puts in controller 1 when the game has no save on its cartridge, is known to need a card, or is known to keep extras on one and has no known rumble. The owner binds the game and card ID. Preserve both files together: the game doesn't open on Auto with only one of them. |
| `gameboy/<digest>.sav` | The save of a Game Boy cartridge in a Transfer Pak, keyed by the ROM's SHA-256 (of the ROM itself, so a ZIP holding it shares the save), in the [Game Boy save format](../pinch64-host/src/game_boy_save.rs): battery RAM, then a 48-byte clock footer for a cartridge with a timer. |
| `cheats/<digest>/` | The `saves/`, `paks/` and `gameboy/` files of that game when played with cheats, laid out as in the profile. Each starts as a copy of the profile's own file, which play with cheats never writes. Deleting the folder makes the next such start copy again. |
| `together/<digest>.sav` and `together/<digest>-cheats.sav` | Cartridge progress of the last game with another player that this profile hosted, without and with cheats. The second starts as a copy of the first. A file of the wrong length, or lost with its backups still there, is moved with them into `<file>.damaged-<n>/` before new progress takes its place. |
| `together/<digest>-pak.mpk` and `together/<digest>-cheats-pak.mpk` | The same for the Controller Pak in controller 1, which a room has if the game has no save on its cartridge or is known to need one. For the latter games, a Pak that they left half-written counts as damaged too. |
| `setup.bin` | Profile defaults. |
| `ports-<digest>.bin` | A game's saved connections and Paks, which can name a numbered card. If the file is damaged or from a newer version, no launch mounts a card that it could have changed, unless that port has a choice for this window. `repair_game_ports` returns the game to the profile's choices and keeps the file as `.unusable`, or `.unusable-2` and so on beside an earlier one. |
| `keyboard.bin`, `gamepads.bin` and `sticks.bin` | Key bindings, digital input bindings per port and stick ranges per port. |
| `controllers.bin` | The button layouts of controllers that the player set up because SDL has none, up to 32, by the kind of controller. |
| `gamepad-order.bin` | Which kinds of gamepads come first when they are connected together, up to 32. |
| `gamepads-<digest>.bin` | The digital input bindings of one game, on every port, and whether it uses them instead of the shared ones. `delete_own_buttons` deletes it. `repair_own_buttons` returns the game to the shared ones if the file is damaged or from a newer version, and keeps it as `.unusable`, or `.unusable-2` and so on beside an earlier one. |
| `toggles.bin` | Buttons that toggle, or repeat while held, on each port. |
| `speed.bin` | Fast-forward limit, slow-motion speed, fast-forward sound, the two speed keys, the player hotkeys, the gamepad Back shortcuts, whether a game goes on in the background, and whether rewind is on and its key. |
| `launch.bin` | Whether a game that opens goes on from where it ended last, and whether the last one opens when the player starts. |
| `launch-<digest>.bin` | Where one game starts when it opens: like every other, where it ended last or from its beginning. `change_game_start` goes to the next choice, or returns the game to the shared one if the file is damaged or from a newer version, and keeps it as `.unusable`, or `.unusable-2` and so on beside an earlier one. |
| `reopen.lock` | Held by the window that may open the last game by itself. It has a byte in it until that has worked (`ReopenMark`). |
| `text.bin` | How large the player's own text is, in percent of its normal size. |
| `appearance.bin` | The player's choice of System or True black. |
| `volume.bin` | How loud the sound is, in percent. A mute isn't kept. |
| `display.bin` | How the player draws the picture: fit, whole multiple or stretch, how much to crop at the edges, smooth or sharp scaling, television lines, whether fast flashing is softened, and whether games are drawn at double resolution. |
| `display-<digest>.bin` | The same choices for one game, and whether it uses them instead of the shared ones. `delete_own_display` deletes it. `repair_own_display` returns the game to the shared ones if the file is damaged or from a newer version, and keeps it as `.unusable`, or `.unusable-2` and so on beside an earlier one. |
| `wider-view-<digest>.bin` | The game’s wider view and its optional correction for flat pictures. `change_flat_shape` toggles the correction only while the wider view is on. The file uses version 2 while the correction is selected, otherwise version 1. Both versions use the same lock. `change_wider_view` turns it on or off, or returns it to off if the file is damaged or from a newer version, and keeps it as `.unusable`, or `.unusable-2` and so on beside an earlier one. |
| `internet.txt` | The address and port that this player last hosted with over the internet: `<address>:<port outside> <port here>`. Neither is used until the player turns it on for a game. |
| `window.bin` | Normal desktop window size and maximized preference. |
| `recent.bin` | Game and add-on paths, Transfer Pak selections and Game Boy ROM identities, the names of the chosen cheats and SHA-256 before and after any patch of up to eight games that recently started, newest first (Slint Home). Deleting it also forgets which cheats were on, so `--cheats` starts from the file's own state; it holds no progress. |
| `library-folder.bin` | The games folder (Slint Home). |
| `favorites.bin` | Favorite games (Slint Home), as SHA-256 digests of their normalized images. |
| `artwork/` | One picture for each game that a person gave one (Slint Home): `<SHA-256>.cover.png`, a small copy named by the digest of the normalized image. Deleting it removes the pictures only. |
| `library.bin` | Index of the games in that folder: paths, sizes, times and content digests. A cache that can be deleted at any time. |
| `screenshots/` | PNG screenshots of the game picture (the screenshot key, F10 by default, or its Back shortcut, the top face button by default). |

### Resolving settings

Explicit choices in the current Home setup take priority over saved game
preferences, which in turn override profile defaults. A live Pak swap
alone leaves the next launch unchanged. An Auto choice asks the player
to resolve the device. An inherited choice delegates to the profile.
Keep these distinct in the UI, files and tests.

For [qualified revisions](../../docs/HARDWARE_RESEARCH.md#special-devices),
Auto can replace an unassigned port with a voice unit or mouse. An explicitly
connected controller keeps its port. Continue, quick loads and movies can
restore the ordinary layout on that Auto port or the empty Transfer Pak
that Auto previously selected for game 3. A fresh start uses the current
defaults. Rooms keep their ordinary controllers.

Rumble Paks of controllers 2 to 4 never refuse a state. Whether a slot holds
one or is empty, it stays as the session has it, and the game sees the change
as one made during play. Every other difference in the Paks still refuses it.

A Transfer Pak chosen on Home overrides the next ordinary launch. Once the
game starts, its recent entry remembers the Pak and the window releases
that choice for the next game. Saving defaults keeps the previous accessory.
Neither setup nor per-game port settings store cartridge paths.

Version 8 of `recent.bin` appends four port records per game in list order.
Each byte selects no binding (0), an empty Pak (1), or a cartridge without
(2) or with (3) a timer. A cartridge adds a portable native path and 32 bytes
of SHA-256 over the full ROM inside any ZIP. When a game has bindings
but no single source digest (a multi-game ZIP), its four records are
followed by the 32-byte SHA-256 of the selected N64 image before patching.
Choosing another member refuses the launch. Forget the entry to start
with another member. Versions 1–7 have no bindings.
The player writes version 7 when no entry has a Transfer Pak binding,
so Preview 25 can still list those games and offer Continue for compatible
states. An unchanged list keeps its existing format until rewritten.
Even one empty Transfer Pak binding requires version 8 for the list.
Preview 25 cannot read that list. Forgetting a game removes the binding
and leaves its cartridge save alone.

- [Setup](../pinch64-sdl/src/setup.rs) begins with `P64SET`, a version,
  memory code, four connection codes and four accessory codes. Memory
  values 0 and 1 select 4 and 8 MiB. Connections 0, 1 and 2 select Auto,
  Connected and Empty. Accessory codes 0, 1 and 2 mean No Pak, Controller
  Pak and Rumble Pak. Version 1 stops there. Version 2 also requires a
  final 1 to enable pause on solo disconnect. Both require memory 0 or 1.
  Version 3 requires Auto memory (2) and a final pause flag of 0 or 1.
  Version 4 accepts all three memory codes with either flag and adds
  Auto accessories (4).
- [Game ports](../pinch64-sdl/src/game_ports.rs) begins with `P64PRT`,
  a version, the 32 digest bytes and four connection codes. Version 1
  inherits all accessories. Version 2 adds four accessory bytes. Code 3
  on either kind of choice inherits the profile. Version 3 adds Auto
  accessories. Version 4 adds codes 6 through 9 for explicit card numbers
  1 through 4. Code 5 stays reserved. The writer selects the earliest
  version that represents the choices.
- [Keyboard](../pinch64-sdl/src/keyboard.rs),
  [gamepad buttons](../pinch64-sdl/src/pad_bindings.rs) and
  [stick settings](../pinch64-sdl/src/stick_settings.rs) use `P64KEY`,
  `P64PAD` and `P64STK` with a version: 2 for the keyboard and 1 for the
  others. Keyboard version 2 adds the half tilt key after the 18 keys of
  version 1. A version 1 file still loads: its keys stay, and half tilt takes
  the key of the layout with the same stick keys, D for any other, or the
  first free letter if that one is taken. An older build can't read version 2,
  uses its defaults and leaves the file. The stick record stores four
  dead zone and full travel byte pairs. A game's own gamepad buttons use
  `P64PAG` version 1: the 32 digest bytes, a byte that is 1 while the game
  uses them, and the 56 source bytes of `P64PAD`. [Center and travel
  measurements](src/player/stick_center.rs) follow a connected device
  until disconnection, SDL remapping or game exit.
- [Toggle settings](../pinch64-sdl/src/toggles.rs) use `P64TGL` version 2
  and a little-endian 16-bit button mask for each of the four ports, first
  for the buttons that toggle and then for those that repeat. No button is in
  both. Version 1 had only the toggles and still loads. An older build can't
  read version 2, uses no toggles and leaves the file.
- [Appearance](../pinch64-sdl/src/appearance.rs) uses `P64THM` version 1
  and one byte for System (0, also the default) or True black (1). System
  contrast takes precedence without changing the file.
- [Window settings](../pinch64-sdl/src/window.rs) use `P64WIN` version 1,
  nonzero little-endian 16-bit client width and height in logical pixels
  and one maximized byte (0 or 1). The desktop fits the size to the
  available display and writes a changed preference once on clean close.

Keep damaged or unsupported records intact. Defaults may still be usable.
When an unreadable game preference could select a different numbered
card, automatic mounting can stop before progress opens. A concurrent
edit can also prevent a settings update. Reopen to see the current file.

### Cartridge stick range

By default the [shared input code](../pinch64-host/src/input.rs) treats
a radius of up to 12 signed stick units as rest, about 9% of full travel. Beyond
that radius, input scales linearly to a guest radius of 85. Full diagonal
travel gives about 60 per axis. A keyboard direction overrides its axis
at full travel, or at a radius of 40 while the half tilt key is held.
Combining both axes still respects the circular limit, or the smaller
circle if both are half tilted keys.

The player can change the dead zone and full travel per port. Libretro
[applies its choice of dead zone](../pinch64-libretro/README.md#left-stick-dead-zone)
after the frontend processes RetroPad input. Keep the original samples in
recordings and direct-load diagnostics.

The maximum follows [libdragon’s approximate range for an original stick](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/include/joypad.h#L242-L275).
The [SDK recommendations for games](https://ultra64.ca/files/documentation/online-manuals/man/n64man/os/osContGetReadData.html)
describe a smaller usable range. The circular limit and resting zone are
player policy. Exact gate shape and hardware origin reset need separate
qualification.

### Writes, copies and recovery

A save belongs to the machine until the service publishes it. If the game
issues an EEPROM write while the board is busy, it can reject the write.
A retry by the game can still succeed. Buffered EEPROM skips the normal
delay and uses the same progress file. Use an explicit copy before
resuming a buffered session. A file with the expected size and digest
can still contain incomplete game progress.

For cartridge saves and cards, compare the active file with the last
known bytes before publishing changed progress. Closing also rechecks
previously published data. An external replacement can block closing even
when the guest has made no further change. Report the affected medium,
keep the session for retry and let independent media save.

If storage fills before replacement during solo play, keep the warning
and wait one second of host time before automatically retrying that file.
Other files can still save. Use the latest guest bytes at each attempt.
Ending the session or choosing **Retry save and end** rechecks immediately.
A conflict or a failed directory sync after replacement keeps its usual
checks without that delay.

A failed write to the clock alone still allows the game to end. Clock control and
block 1 are protected progress. Clock time follows the loaded state.
During play the service retries the initial write and changes to the
clock settings. Ordinary close also tries to save the resulting time.
A final clock failure can appear only on standard error. **Copy saves
and end…** leaves the clock out and skips that last attempt. A wrong-length
`.rtc` stays untouched and unused. In that case the clock starts at
local time and runs without saving.

A Game Boy save follows the cartridge rules. The service tries to write
a RAM change at the next field unless the file is waiting for space.
A timer change alone is written as the session ends, and
the footer's write time is never compared, so a session that changed
nothing rewrites nothing. A cartridge without a file gets one at the
guest's first RAM change, or as the session ends if a timer is all it
keeps. Until then the timer of a cartridge that also has RAM is not
kept: the next session starts it again at day 0. A file another emulator wrote, with a 44-byte footer, RAM alone
or MBC2 cells with their unused high bits set, is compared in Pinch64's
form and written back in it, as 48-byte footers and clear high bits,
only when progress changes. One cartridge can be in
one Transfer Pak at a time, and a Transfer Pak cannot be inserted or
removed during play. A save state loads only when every Transfer
Pak cartridge's RAM matches, and a cartridge with a timer must also be
at the same guest tick, so in practice a state taken earlier does not
load while such a cartridge is inserted.

[The save states](src/states.rs) of a game are `states/<SHA-256>.state` for
slot 1 and `states/<SHA-256>-2.state` to `-5.state` for the others, in the
folder that holds its progress: the profile, or `cheats/<SHA-256>` for a game
with a cheat file. `<SHA-256>` is that of the image as played. Each capture is
written on a thread of its own, the newest one of a slot last, and ending the
session waits for it. A failed write sets `state_unkept` and blocks nothing.
With the same game in two windows, the last capture of a slot stays.

A capture gives the slot's file the name `…-replaced.state`, with its
picture, unless both are the same point or the slot's is damaged. The new file
is complete by then, so a full disk or a refused rename changes neither. An empty slot
still offers an earlier state. Captures that come faster than they
can be written leave out all but the last two of a slot.
`Action::UndoSave` exchanges the two files of the current slot with renames
alone, while a lock on the folder keeps out other windows. It refuses a
damaged earlier state, and a slot that isn't as this window last saw it
(`StateResult::SlotChanged`). If the process ends during either, the next open or
use of the slot finds the file that waited as `…-replaced.state.aside` and gives it
its name, and the pictures follow their states by digest. `Observation::undo_save` says what it would do. The
modification times stay with the states and tell the newer one. The guest and its
progress don't change, and loading is a separate action with all its checks.

`Player::next_state_slot` or `previous_state_slot` changes the slot during play or in a
paused game, but not while a request is pending, and a session starts at the
slot whose file is newest. A file is read at the first load from its slot in a
session that has not captured one there. A core built from other
sources can restore it only if it lays snapshots out in the same way (D31), and
then the result is `StateResult::LoadedOtherVersion`. Every check for newer progress applies as
for a state of this session.

A [picture](src/state_picture.rs) of 320 by 240 pixels is stored after its
state, as `.png` instead of `.state`. `Player::request_with` takes what the
window shows; right after a load, a new state takes the picture of the state
loaded. The state's digest follows the image in the file, so a picture beside
any other state is not shown. It is read when the game opens and with its
state. A failed picture never fails the state. The point where a game ended
last has one too, taken with `Action::Return` or `Action::End` and removed with
its state.
`left_off_picture` reads it while no game is open, by the digest of the game
after any patch, and from the game's cheats folder if it was played with cheats.

`Action::End` ends a game only once that point is captured and written, if
the game leaves one. After a failed capture or write the game stays open,
paused, and `unkept_ends` counts it. The player can retry or resume;
`lose_place` ends it anyway while ordinary progress checks still apply.
After `Action::Return`, Home reports a point that couldn't be kept.

`can_go_on` says, by the same digest, whether to offer that point while no game
is open. It reads only the head of the state and compares file times, so it
finds a state of another layout and newer progress, but not damage or other
Paks. For recent games, `can_resume_recent` also checks the remembered
Game Boy digests by port and the ages of their saves. Buffered EEPROM and
Game Boy timers stay excluded. A timer must match at the exact guest tick.
`Player::open_left_off` checks everything: it opens the game, compares its
digest with the one offered, and restores the point before the first request
runs. The session starts paused either way. `state_result` says `Loaded`, or why
the game is at its beginning instead, and then nothing in the profile changed.

`Player::open_as_chosen` does this for a game whose digest isn't known yet, if
the game's own `GameStart` (`launch-<digest>.bin`) asks for it, or else
`LaunchSettings::resume` (`launch.bin`) does. Otherwise, and without a file for
the point it plays from its beginning. Before it restores the point, it creates
an empty file with the same name that ends in `-end.trying`. If it can't, it
leaves the game at its beginning with `StateResult::Unnoted`. The file goes away
once the game went on for ten seconds of its own time, restarted, went to
another state, ended without having stopped or has a new point, and also if the
player cancelled the launch. If it is there the next time, the session starts
paused at its beginning with `StateResult::WentWrong`, so a game that brings the
player down does so only once. It also stays if the graphics card was lost
during the restore. `Action::Continue` tries again and clears it the same way.

[Host storage](../pinch64-host/src/storage.rs) coordinates participating
local writers. Linux locks the existing destination or uses a directory
lock for creation. Windows uses `.pinch64-publish.lock` in the destination
directory during publication. Keep paths and links stable. These measures
cannot prevent an unrelated editor or a sync tool racing publication.
A failure before replacement leaves the old destination intact. If
directory sync fails after replacement, the new file is visible but its
durability is uncertain. Compare with that replacement on retry. Keep
the source, active files, owner records and history.

For a new card, owner record or import, the writer syncs a staging file
before giving it the final name. On a drive without hard links, such as
FAT32 or exFAT, the filesystem must support moving the file without
replacing an existing name. Otherwise creation fails. An interrupted
creation can leave a `.partial` file. The next attempt leaves it alone.
An existing empty or damaged card still requires recovery.

- **History.** Look beside each save or card for `<filename>.previous`.
  A retained generation is `pinch64-<sha256>.raw` named for its bytes.
  During play this keeps the two most recent distinct outgoing versions,
  the version at open or insertion and the last whole save that went out.
  These can overlap. A game can write one save in many parts and reject
  the file if play ends between them. A save counts as whole when the game
  leaves it alone for 600 more requests, about ten seconds. That is an
  estimate. Hexen paused for up to 211 inside one save on a Controller Pak.
  A [room](../../docs/MULTIPLAYER.md) counts agreed requests, including
  those while the host waits to write the file. The estimate applies to
  versions the host wrote. A cartridge clock keeps only the two outgoing
  versions.
  Restarting the game during such a save can leave part of it standing, so
  the whole save before it then stays too, until another such restart.
  The latest four generations from before open or insertion also stay
  until a later one, since the version at open can itself be incomplete.
  Together these are up to nine generations. Rotation can temporarily need
  room for ten plus active and staged files. The latest four can miss the
  last whole save in rare cases, such as an end soon after such a restart.
  After reopening, modification time helps select a verified older copy. It
  cannot prove which version the user wants. An interrupted replacement may
  leave extra files or a generation identical to the active file.
- **Missing media.** A remaining history directory can reserve a slot.
  Refuse an implicit blank start in place of that history. Check the
  selected file against the slot and digest before recovery. A dedicated
  game card also needs its matching owner. Recheck both sides of a
  replacement after confirmation. Keep an independent copy before play,
  since later writes can rotate out the selected generation.
- **Copy saves.** A new `Pinch64-copy-N` directory holds completed
  cartridge progress and mounted cards under their raw filenames.
  Save states, game images, the separate clock file and Game Boy
  saves are excluded. A copy alone leaves a blocked write unresolved. When
  concluding a session by copy, a still-pending cartridge operation can be
  lost. Concluding by copy first writes the Transfer Pak cartridges' saves
  in place; it is not offered while one of them is failing, and the
  session stays open if one cannot be written then. After a transfer
  between the two cartridges, the profile holds only the Game Boy half
  until the copy's cartridge save is restored.
- **Copy progress of a room.** A new `Pinch64-together-N` directory holds the
  progress that a room keeps under the raw filenames of play alone. It can
  contain a cartridge save with its chip suffix if selected, `controller-1.mpk`,
  or both. It has the same receipt, so the import below takes it.
- **Receipt.** [The receipt reader and writer](src/progress/receipt.rs)
  use `complete.sha256`. The ASCII first line is `Pinch64 copy 2`. Each
  entry has a lowercase SHA-256, two spaces and the original filename.
  Cartridge data comes first when present, followed by cards in port
  order. The last line is `end`. Every line ends in LF. The reader can
  verify a selected entry even if a sibling file is missing. Preserve
  the folder and receipt together. Legacy empty `complete` markers have
  weaker guarantees. Never create a marker to recover an incomplete copy.
- **Import.** Confirm the normalized game, save board, selected member
  and destination. A missing save can be created immediately. Replacing
  an existing save requires review. A foreign `.eep`, `.sra`, `.fla`
  or `.srm` needs the correct game even when its size matches. A multi-card
  import may leave earlier successful cards in place if a later one fails.
  [The service](src/progress.rs) keeps import and export separate from
  save states. Check the source bytes as well as the converted result.

## Reading a desktop report

See [the producer](../pinch64-slint/src/report.rs),
[the preview workflow](../pinch64-slint/src/app/diagnostics.rs) and
[the comparison tool](../../crates/pinch64-bench/src/player). Use the generated
JSON preview for the selected observation. A successful save publishes
those bytes to a new `.json` file, even if the session changed during the
chooser. The report stays local. Review it before sharing.

- Current reports use `schema` 1 and `scope` `pinch64-slint-player`.
  The comparison tool also recognizes historical `pinch64-qt-player`
  reports. Keep these populations separate.
- `build` identifies architecture, Slint version, the running
  executable's SHA-256 and the `commit` that the package's `MANIFEST.json`
  names. Both are read once per process. `executable_sha256` can be null.
  `commit` is null unless that manifest lists this executable's SHA-256, so
  also in a build from source. `backend` records the window system,
  Slint backend, renderer and graphics API separately from the configured
  guest renderer. A software UI still needs the guest Vulkan path.
- `backend.guest_vulkan` requires an active session and usable device
  observation. It reports numeric IDs, raw versions, device type and
  imported or mirrored RDRAM. Its [profile](../../docs/GRAPHICS_STRATEGY.md#device-capability-record)
  records the checked limits, selected paths and any import fallback.
  A capability refusal at Home can instead include `backend.guest_refusal`
  with the stage, property and compared values. The report omits device
  and driver names. For active sessions check `session.timing_contract`,
  `cpu_engine` and `rsp_engine` separately from graphics. The first is
  `exact`, or `fast` while the [fast engine](../../docs/ARCHITECTURE.md#fast-engine)
  runs the game. `timing_reason` says why: `default` is the player's own
  choice and `developer` a forced one (see below), both in a room too, and
  `not_switched` a game that has yet to reach the chosen engine, at its start
  or after loading a state from the other one. `room` says whether the game
  was opened with other players, whose computers can also hold it up.
  `cpu_engine` is `native` while the fast engine of a build that
  [compiles busy CPU functions](../../docs/ARCHITECTURE.md#compiled-cpu-functions)
  runs, and `reference` otherwise.
  Collect graphics identity outside ordinary timing runs. The Slint
  graphics observer adds a flush.
- `session.timing.requested` and `running` give the name, version and
  fixed costs of the chosen and current [timing profiles](../../docs/ARCHITECTURE.md#fast-engine).
  `last_restore` is null until a successful slot load, Continue, undo or
  redo of a load. Then its `profile` gives the timing in that state and `matches_request` says whether it agrees
  with this session's choice. For example, if the player loads an Exact
  state and later runs Fast, the last restore still says Exact and false.
  A failed load, a save or a pause leaves that record in place. A restart
  or a new game clears it.
  A state taken before Fast takes over is Exact. The state cannot tell
  which engine the earlier player requested or when it switched.
  Matching profiles alone cannot establish identical play.
- Read `outcome` and `failure_category` before comparing sessions.
  `observed` means no reported failure category. A failing recovery can
  also identify a `recovery_target`. The JSON omits game names, local
  file paths, save contents and the list of conflicting files.
- Fields below belong to `session`. `phase` distinguishes Home, Playing,
  Paused and Interrupted. A requested Auto setting can resolve differently
  on different games. Compare requested and active hardware separately.
  `save_board` can be known even after a failed open at Home. Active Pak,
  engine, picture, pacing and audio observations require a session.

### Progress and execution

For EEPROM boards, `eeprom_activity` counts commands at Joybus exchange,
before the SI reply. `writes_accepted` includes pending writes. In
[buffered mode](../pinch64-core/src/m1/si/eeprom.rs) (`buffered`), a write
becomes due at the SI reply, skipping the usual programming delay.
Neither acceptance nor completion proves the file reached disk.
`writes_busy` counts rejected writes and `reads_busy` counts reads that
returned erased bytes. Retries count again. Restoring a state leaves
these host counts intact. Restart begins with fresh counts. A
[checkpoint](../pinch64-core/tests/cartridge_ipl3.rs) can contain the
old save bytes and an accepted write that has yet to complete.

Inspect `save_failures` by medium as well as the overall outcome.
The [service](src/progress.rs) identifies each affected file. Pause can
show the local paths. The report omits them.

| Key | File |
| --- | --- |
| `cartridge` | Cartridge save |
| `card_1` through `card_4` | Numbered profile card, even on another controller |
| `cartridge_clock` | Separate clock file. A clock failure alone can leave the outcome at `observed`. |
| `game_card` | The game’s card |
| `game_card_owner` | The file binding that card to this game |
| `game_boy_1` through `game_boy_4` | The save of the Game Boy cartridge in that controller's Transfer Pak |

The reason can be `conflict`, `storage_full`, `write_failed` or
`replacement_unconfirmed`. For that last case the replacement is visible
but the directory sync failed. A report after a successful retry may no
longer show the failure. For `game_card_owner`, a conflict can mean
that the service could not read the binding. Check the file and its
permissions before concluding that another program changed it.

### Fast-forward and slow motion

`Player::set_fast_forward` asks for fast-forward from the keyboard, uncapped
unless the profile sets a limit.
Holding Back with the fast-forward shortcut on the primary gamepad, the
right trigger by default, asks for it as well, only while the game has the
controls. `DesktopIo` follows the profile's `speed().shortcuts` on every
service tick. Only a shortcut source pressed after Back goes down acts: a
button on its press, a trigger when it crosses the Z threshold in event
order. A source that acted does not reach the game until it is released,
even after Back or when its gamepad moves to another port. One already
held, such as Z, stays a game control. During play Back pauses when
released unless a shortcut acted while it was held. Removing the pad
forgets the chord, and a change of shortcuts ends any speed they held. The
event thread must turn the keyboard request off whenever the game loses
its keys. Each timed step reads it
as the step starts. The guest runs exactly as at 1x: the same requests,
inputs and guest clocks. Only host behavior changes:

- Steps start without waiting unless a limit is set. Audio is muted unless
  the profile turns fast-forward sound on: each step drops its guest audio
  and clears the output queue. With sound on, each step delivers its audio
  through `pinch64_host::TimeStretch`, which shortens it at the same pitch
  by the guest's audio rate over real time (decayed sums with a 250 ms
  time constant, capped at 4), trimmed by 0.8 to 1.25 times by the
  queue's fill. A delivery counts at most 250 ms of real time, so a host
  stall can't hold the speed down for long. Entering clears the queue,
  and its startup silence lasts 55 ms, as long as the stretcher's first
  sequence. Near 1 times the queue has little spare, so device pulls far
  out of step with fields can come up short. A device reset restarts the
  stretch but keeps the speed. Past about 5 times, the queue keeps only
  the newest audio, so it plays in pieces. The
  producer's `AudioHealth` and the device's `PullHealth` requests,
  shortages and trims leave it out until leaving fast-forward discards the
  queue; failed device writes still count.
- Pictures follow a 60 Hz host schedule: a field produces one only when
  its step starts nearest the next due time (with a limit, the first step
  at or after it), and slower hosts picture every
  field. Other fields use `CartridgeSession::set_pictures(false)`, so they
  skip the readback, and the previous picture stays on screen.
- `Observation::fast_forward` reports it while playing, with the guest time
  over host time of the latest 250 ms window.
- Leaving it, by release, pause, frame advance, a return that leaves the
  game paused or a halt, re-anchors the 1x schedule at the current host
  time, so no catch-up burst follows, and restarts audio from an empty
  queue.

The top speed depends on the host and the game. It is bounded by the cost
of emulation and of the RDP commands the guest submits, which are never
skipped.

`Player::change_speed` saves the profile's `speed.bin`: a fast-forward limit
(unlimited, or 150 to 500 percent), a slow-motion speed (25, 50 or 75
percent), whether fast-forward plays sound (off by default) and the
fast-forward and slow-motion keys (Tab and F8 by default), then the hotkeys in
`speed::Hotkey` order: quick save, quick load, frame advance, screenshot,
fullscreen, the GameShark button, the next state slot, mute, quieter and
louder (F2, F1, F9, F10, F11, F7, F3, F4, F5 and F6 by default), then the
first gamepad's Back shortcuts in `speed::Shortcut` order: fast-forward, slow
motion, quick save, quick load, screenshot, the GameShark button, the next
state slot, rewind, the previous game and frame advance (the right trigger, left trigger,
right bumper, left bumper, the top, right and left face buttons and left and up
on the D-pad, then unassigned by default). Assigned shortcuts use distinct
`pad_bindings` button or trigger sources. Byte 255 means unassigned.
`Settings::bind_shortcut` swaps conflicting assignments. A speed key is Tab,
Backquote, F1 to F12 or a punctuation key, a hotkey is F1 to F12, none of them
can be a game control, and all thirteen keys differ. The rewind key takes the same keys as a speed key. `Settings::bind` swaps keys
between controls only when the other control can use the key it receives.
Version 1 files, without sound or keys, and version 2 and 3 files, without
hotkeys or shortcuts, still load with the defaults they lack. So do version 4
files, without the GameShark button, version 5 files, without the next state
slot, version 6 files, without the volume keys, version 7 files, without
`background`, which lets a game go on while another window has the focus,
version 8 files, without rewind (off, Backquote), and version 9 files, without
the previous game. Files through version 10 load with the frame advance shortcut unassigned. If a
default of those is taken, that control gets the first key or gamepad source that is free
instead, so no older control moves. A version 2 speed key saved as F1, F2 or
F10, which became default hotkeys, loads as that control's default, or the
other default if that one is taken, until the next speed save writes it. A
version 11 file is unreadable to older builds, which then use their defaults
and leave it in place. With a limit, each fast-forward step waits its guest
period divided by the limit on a schedule that restarts on entry; those waits,
like slow motion's, stay out of `requested_wait_ns` and `elapsed_wait_ns`.

`Player::set_slow_motion` asks for slower timed play, at the profile's
slow-motion speed, under the same
event-thread rule. Back with the slow-motion shortcut, the left trigger by
default, asks for it from the pad.
Each step waits its guest time divided by that speed on a schedule that
restarts on entry and exit, with audio muted as in fast-forward and every
picture shown. Fast-forward takes precedence while both are on.
`Observation::slow_motion` reports it while playing. Its steps count in
`worker_pacing.slow_requests` and stay out of paced health like
fast-forward's, including their waits, which never enter
`requested_wait_ns` or `elapsed_wait_ns`. The same exits end it.

`Player::set_rewind` goes back while it is on, under the same event-thread
rule, if `speed::Settings::rewind` is on. The worker then keeps a snapshot of
the session once a second of guest time, the last 30 of them, in memory only.
While rewind is held it does no timed play. Every 150 ms it restores the
newest one behind the game, by the same rules as `Action::LoadState`, and runs
one untimed request from there for the picture, without audio or rumble. It
stops at the oldest one, or where the saves or Paks differ from now, and
`Observation::rewind` says how far back it is and why it stopped. On release
play goes on from there on a fresh schedule. Neither its waits nor its
requests count in paced health. A load, an undo and a restart drop the
snapshots. Taking precedence over fast-forward and slow motion, it ends with a
pause, frame advance and the end of the game, as they do.

### Timing boundaries

Use [worker observations](src/player.rs) with the
[host pacer](../pinch64-host/src/pacing.rs). Keep clock progress, step
cost and completion relative to a deadline separate.

| Observation | Scope and interpretation |
| --- | --- |
| `worker_pacing` | Session totals across requests, including those without a field. `guest_ticks` is the current clock and can move backwards on restart or a successful state load. |
| `worker_run` | Latest uninterrupted run of positive guest progress. Omitted before a qualifying request. |
| `worker_window` | Most recent complete interval of at least one guest second in that run. Omitted until then. |

Pause retains the run and window. Resume, restart, a successful load, a
halt, a request without guest progress, entering a frame-advance hold or a
frame-advance step clears them.
Fast-forward also clears them as it starts and ends. Its steps stay
out of the paced `worker_pacing` totals, the run, the window and input
sampling, which all describe 1x play. `worker_pacing.uncapped_requests`
counts them, so a paced interval must see it unchanged. Slow motion does the
same with `slow_requests`. See [fast-forward](#fast-forward-and-slow-motion).
A refused load preserves them. Slint reports `worker_pacing.timeline`, a
counter local to the open session. Restart and a successful state load
change it. Pause, resume and a refused load leave it alone.

For a paced interval on a single uninterrupted timeline, divide the
change in `worker_pacing.guest_ticks` by 93,750,000 and by independently
measured active wall seconds. Include stalls inside the interval. Bound
marker timing error. Count neither frames nor requests as guest time.
For a Resume through Pause, `worker_run.guest_ticks` must equal that
clock change. It sums the ticks of just the run's paced steps. A held
step before the first timed request can advance the clock without
changing any paced request count.

- `worker_pacing.requests` counts timed execution steps. `work_ns` includes
  emulation, rendering, save synchronization, output handoff and stalls
  inside the step. `requested_wait_ns` and `elapsed_wait_ns` cover
  requested positive delays and actual time waiting. A command can
  shorten a wait and host scheduling can extend it. Opening and paused
  idle time fall outside these totals. On a Steam Deck with external
  power, waits in the ten seconds after a late step keep the processor
  busy so that its clock stays up. Elsewhere and on battery they sleep.
  A change of the power source counts within about a second.
- `late_requests` counts finishes past the cumulative guest deadline.
  `max_late_ns` includes lag before a rebase. Lag beyond sixteen current
  request periods, and never beyond 267 ms, resets the schedule and
  increments `rebases`. A late step that stays within it is repaid by
  running the next steps without waiting.
- In `worker_run`, `work_over_period`, `work_over_two_periods` and
  `work_over_four_periods` count work strictly above each multiple of
  that request's own guest period. The counts overlap. A late finish
  can follow a short step if an earlier step left the worker behind.
  `late_bursts` counts groups of consecutive late requests,
  `longest_late_burst` their maximum length and `consecutive_late` the
  open run of late finishes. An on-time finish ends a burst. A rebase
  alone leaves it open. `max_work_request` and `max_late_request` give
  the first one-based session request at the corresponding peak in this
  run. Lateness and its position stay zero when all requests are on time.
- `worker_run.rebased_late_ns` sums the lag absorbed by schedule resets
  during the run. `remaining_late_ns` is the lag left to repay at the
  last completion. It is zero on time and after a rebase, even when the
  burst stays open. For example, two finishes 12 ms and then 8 ms late
  without a rebase leave 8 ms outstanding. Summing the two observations
  would count some of the same delay twice. Neither value adjusts pace.
- `worker_window` includes the whole step crossing the one-second
  boundary. Compare `work_ns` with that window's `guest_ns`. Three
  consecutive windows strictly above 110% set `sustained_over_budget`.
  Five consecutive windows at or below 100% clear it. One long step
  counts toward one window. The flag alone cannot identify a bottleneck,
  establish display timing or confirm uninterrupted audio.

A frame-advance hold (`Action::Advance`, see `Hold`) stops timed requests.
Each step runs one request with the live input sample. Held steps are left
out of the paced request and input sampling totals, but the current
guest clock, field counts and input digest include them. Their audio is dropped and
rumble stays off. Saves synchronize after each step as in play, so a held
step's effects are not isolated. Pause, resume, return and a halt end the
hold. A run toward a Pak change refuses a hold.

### Picture and input

`first_picture` starts at `starting` on open, restart or a loaded
timeline. Any VI field counts as `shown`, including a black field.
Ten guest seconds without one produces `missing`. A stalled host cannot
reach this limit early. `refused_by_boot_code` comes at once when the
cartridge's boot code stopped at its checksum of the game. Check the
failure category if execution stopped. An observed field alone says
nothing about when a monitor showed it.

`picture_quality.mode` is `fixed`. Scale 1 has reason
`only_qualified_setting`, or `double_resolution_refused` when double
resolution was chosen and could not start. Other positive scales have reason
`player_setting`. Missing device scale produces a null scale with
reason `unavailable`. While the worker reports sustained pressure, `limit` is
`no_picture_setting_helps` at scale 1 and `original_resolution_may_help`
above it. It is null otherwise. The flag changes
neither the scale nor the guest clock.

`wider_view` says whether the open game shows more of its 3D scenes at both sides.
`flat_shape` says whether it also keeps scores and menus in proportion.
Both are null in a game with another player, and if the game's choice can't be used,
which leaves it off.

`input_sampling` counts changes to the mapped keyboard and gamepad states
before combining them and applying port and stick settings. A connect
or disconnect can change a gamepad state. Repeating identical state
adds no sample. In each of `keyboard` and `gamepads`, `samples` counts
requests that picked up a change. `superseded` counts intervening
changes overwritten before pickup. Press and release between steps can
produce one sample and one superseded change with neutral final input.
`last_request` is the one-based session request or zero before the first
sample. `last_wait_ns`, `max_wait_ns` and `total_wait_ns` measure
publication to pickup using a monotonic clock. Leaving gameplay discards
pending changes. The session totals exclude physical device latency,
time before publication, guest polling and display.

In a room, `Observation` counts only local changes, before assigning
controllers to seats. `last_request` identifies the paced request that
picked up the change, even when the room applies it several requests
later. Waiting for a peer after pickup adds no time to that sample.
A change published during that wait counts from publication to the
next pickup. A request abandoned before it runs adds no sample.
The Slint room menu has no Diagnostics button.

For a deliberate comparison, set `PINCH64_INPUT_DIGEST=1` before opening.
`input_sha256` fingerprints the effective four-port inputs at worker
requests. It spans the paced `worker_pacing.requests`, the
`uncapped_requests` and `slow_requests` of fast-forward and slow motion,
and frame-advance steps, including
across restarts and loads. UI events and paused idle time add no requests.
It leaves out the GameShark button, so equal digests don't prove equal play
when a cheat uses it. Reopen for a fresh sequence. The digest can identify a known sequence.
Keep it off for ordinary reports. See [headless comparisons](../../docs/TESTING.md)
for matching `--input-digest` observations.

To compare a fault on both engines, set `PINCH64_ENGINE=accurate` or
`PINCH64_ENGINE=fast` before opening the game. It is for developers: no
setting offers it. Without it the player chooses (`EngineChoice::DEFAULT`):
the fast engine on x86-64 and the exact one elsewhere, in rooms too. Every
player of a room needs the same engine. Otherwise it refuses to start, because
the contract names the timing. The player writes
a line to standard error when a game changes engines. The variable also
decides the engine of the progress tests:
`PINCH64_ENGINE=accurate cargo test -p pinch64-player --lib -- player::progress_tests`,
and of the room tests: `-- player::room`. CI runs two of those on the exact
engine too.

### Audio delivery

[The mixer and callback](src/audio.rs) count 48 kHz stereo frames at
the player queue before SDL conversion. Check
[the queue policy](../pinch64-sdl/src/sound.rs) for thresholds.
The worker publishes producer totals and `low_at_step_start`. Current
queue depth and the other pull counters come from a separate queue
observation. A callback can run between worker publications. Pausing
clears the queue. Use session totals to examine earlier demand.

| Field under `audio_producer` | What it counts |
| --- | --- |
| `batches` and `unavailable_batches` | Processed batches and those skipped when output was unavailable or reset during conversion. |
| `peak_queued_frames` | Largest depth after a delivery, including startup silence. |
| `dropped_frames` | Oldest frames discarded to enforce the 12,000-frame limit, including the skipped prefix of an oversized delivery. |
| `dry_restarts` | Continuing batches planned with fewer than 16 frames queued. A full pull can drain the queue exactly. |
| `startup_silence_frames` | Silence queued on the first delivery of an interval, including a partial top-up if frames remain. |
| `recovery_silence_frames` | Reserve added after a short pull. Several short pulls before the next delivery trigger a single refill of 2,400 frames (50 ms). |
| `repeated_frames` | Extra frames queued to repeat sound when the queue ran low. A batch interrupted before it reaches the queue adds none. |

When the game falls behind for a moment, 1x sound goes on at its pitch
instead of breaking off. While the queue is lower than ordinary turns of
pulls and deliveries make it, each delivery plays 5 to 20 ms of the newest
sound a second time, joined where it fits best. No sound is held back for
this. It covers a second at about 0.8 times real time for pulls of up to
1,600 frames. In a slower one, or with larger pulls, the queue can still run
dry, and a refill follows. A stretch
below real time stays one: `worker_pacing` and `worker_window` count it as
before, and `repeated_frames` says how much sound filled it.

A dry restart alone does not trigger a refill. Pause, a break in guest
batches, a state load or device reset starts a fresh interval on the next
delivery and cancels a pending refill. After a gap in guest audio, queued
sound can finish playing, but the new interval never repeats it. The silence
counters exclude quiet guest PCM and unmet demand. Some queued silence
may be cleared before any device receives it.

`volume` in the report is the player's own, in percent, and whether it is
muted. The callback applies it to what it hands to SDL, so no count depends
on it, and the volume that the system gives the player is not in it.

For `audio_callback`, positive demand measurement begins with the first
queued batch, including startup silence. An interval break disarms it
until new output arrives. Session totals survive the break and restart
on a new game.

- `queued_frames` is the current depth. `requests` counts measured
  pulls. `low_after_pull` counts pulls leaving fewer frames than that
  pull requested, including full pulls. `short_pulls` counts pulls that
  could not be filled. `missing_frames` sums their deficits.
- `first_short_pull` is null until the first measured shortage. Older
  reports omit it. The first shortage stays in the report for this game
  even after Pause, a refill or a device change. `pull` is its one-based
  position among measured pulls. Subtract `supplied_frames` from
  `requested_frames` for this pull's deficit before submission to SDL.
  The callback also samples the worker's position once. For example,
  `worker_request: 34` with `during_request: true` means the worker had
  started its 34th paced request and had yet to publish its completion.
  With `false`, it had finished 34 and had yet to start 35. Compare with
  `max_work_request` and `max_late_request` when the same run is still
  visible. A matching number alone cannot explain the shortage. The
  sample can be newer than the report's separate worker observation.
- `low_at_step_start` counts worker steps that sampled low reserve.
  Several steps can observe one low interval. A refill can also clear
  the signal before the next step.
- `trimmed_frames` counts additional stale frames discarded when pulls
  resume after at least 2,400 frames overflowed without a positive pull.
  A full 12,000-frame queue followed by a 512-frame pull then discards
  6,688, supplies 512 and retains 4,800. A zero-length pull leaves the
  trim pending. Clearing the queue cancels it. After a 1x step finishes late without
  a rebase, the next paced step first drops the oldest queued frames
  above the 2,400-frame target plus the latest pull, before adding its own
  field. Up to 20 ms of them stay, so that the sound joins well. A repaid burst
  then skips audio, often about as much as was repeated or refilled before,
  instead of leaving it delayed. Those frames count here too, so they can
  overlap `recovery_silence_frames`.
- `failed_writes` and `failed_write_frames` count rejected submissions
  to the SDL stream and the frames offered in them, including silence.
  These counters can include the final drain. A device recovery keeps
  the totals. Keep failed submissions separate from queue deficits,
  overflow and trims.

The desktop can run with no audio output. When SDL desktop services are
active, failed opens retry at one-second intervals. SDL handles migration
among live outputs. A temporary gap between requests alone leaves the
device open. Check the actual endpoint and output separately. These
counters can characterize queue pressure, while claims about audibility,
latency or speaker output need native playback evidence.

## Verification

Run the [service and generated UI checks](../../docs/DEVELOPMENT.md#ci-and-merge-contract) separately.
Use [report tests](../pinch64-slint/src/report/tests.rs) for field presence,
failure categories and preview publication, and
[comparison tests](../../crates/pinch64-bench/src/player/tests.rs) for consumer behavior.
A parser accepting an authored observation establishes format coverage.
Use a real session for timing claims, byte comparisons for persistence
and an isolated installation for package claims.
