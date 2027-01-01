# pinch64-android

The default Android adapter runs the M1 direct-load diagnostic
([M1-04](https://github.com/boburning/pinch64/issues/24)). It builds
`libpinch64_android.so` (`cdylib`), which the Kotlin app in
[`android/`](../../android/README.md) loads, and an `rlib` of the same
JNI-free adapter logic for host tests.

## Diagnostic

The guest machine, guest time and snapshot contents belong to `pinch64-core`;
the session (load, reset, one field per request, state envelope) belongs to
`pinch64-host`. This crate adds only what the Android adapter itself does:

| Part | Behaviour |
| --- | --- |
| `Instance` | One loaded program. `run_field` holds the controller state for one guest field and reports a new scanout, none, or a stopped guest (kept until reset or a restored state). |
| Video | The field's new scanout, converted by `pinch64-host` to XRGB8888 and copied out as opaque Android `ARGB_8888` colours. A field without a usable new scanout (none, outside the diagnostic subset, or without a whole frame of pixels) reports none, and the app keeps showing its previous frame; a scanout outside the subset is named by `videoError`, for the app's status line. A reset or restored state forgets the last field's frame, PCM and video error. |
| Audio | Not played yet. Each field's PCM is drained and only reported in the trace line. |
| State | `pinch64-host`'s envelope, unpadded: the same bytes as a desktop state file, so either adapter restores the other's state for the same program. A rejected state leaves the instance unchanged. |
| Trace | `trace_line` writes the shared per-field trace format, as the desktop and libretro adapters do. |
| JNI (`jni` module) | Static native methods of `io.github.boburning.pinch64.Native`: `load` returns a handle that the app's lifecycle owner uses from one thread at a time and releases exactly once. The null handle throws `IllegalArgumentException`; any other stale handle is outside the contract. Invalid arguments throw `IllegalArgumentException`; JNI failures and panics throw `RuntimeException` and do not unwind into the JVM. |

The Android lifecycle owner accepts only the latest program choice.
If a load finishes after a newer choice, it releases the unused handle
on the native dispatcher. The separate `writePrivateFile` call takes a
fixed app-private path and serialized bytes. It uses
`pinch64_host::write_owned_state`, throws `IOException` before replacement
on failure and returns false if the directory sync fails after replacement.
Only a confirmed write returns true.

The JNI layer uses the [`jni`](https://crates.io/crates/jni) crate's
default features only; it does not start or embed a JVM. The crate builds and
tests on Linux, so it is a normal workspace member: `cargo test` runs its unit
tests, and `pinch64-desktop`'s `tests/replay.rs` replays the recorded M1
sequence through `Instance` alongside the desktop and libretro adapters. Those
host runs cover the adapter logic, not Android.

## Optional cartridge session

With `game`, the debug app adds a Slint NativeActivity. Android owns
the picker, activity lifetime, native confirmation dialog and audio sink.
A dedicated Rust worker owns one `CartridgeSession`, its renderer, input,
resampler, pacing and the lifetime locks for ordinary progress.
It can run the next field while one reader finishes the previous pending
scanout. Handoff waits for that reader if needed. Only owned pixels
or a clear reach the Slint window through a single replaceable slot.
A dark VI field clears the image. A request without a field keeps it.

Surface replacement keeps the same game and reader. Suspension clears
input and host audio. After requesting suspension and before resuming,
the adapter [cancels touches in Slint](../../docs/DEPENDENCIES.md#android-cartridge-player).
This releases a pressed control without a click and clears the old finger
ID even if Android omits the release. A delayed press while inactive
cannot capture the next tap. Only resumed, focused play with a surface
advances the machine.
End finishes drawing and drains the reader before checking
both saves. A failed reader prevents resuming play or offering a shortcut,
but still allows a confirmed close. Closing revokes queued pictures and
joins the reader before dropping the renderer.

When Android [hands a configuration change to a new activity](https://developer.android.com/reference/android/app/Activity#onRetainNonConfigurationInstance()),
the [cartridge worker](src/game/worker.rs) keeps the machine, renderer,
save locks and any stopped error on its original thread. It stops the
old audio, drains drawing, revokes queued pixels and joins the reader
before acknowledging detachment. A pending End takes the Cancel path
with its usual storage checks. A reader failure stays failed.

Only the immediate successor can take the worker connection. The
activity loads the native library through the app class loader before
starting the native loop. A private JVM field holds the channel and
join handle through JNI until the replacement takes them once. This
handoff has no activity, view, document bytes or serialized pointers.
If the new window fails to start before taking the connection, the
activity retires that incoming worker after the native loop exits.
It makes the usual final save check and releases both locks.
The new activity starts with fresh commands, focus tracking and picture
delivery. Android can preserve a focused window without sending a new
[focus change](https://developer.android.com/reference/android/app/Activity#onWindowFocusChanged(boolean)).
The UI thread samples window focus before forwarding Resume. Later focus
changes and surface loss still suspend play. A game stopped on a save
error displays that error over an empty frame until retry.
Without a successor the worker makes its final progress check and exits.
Android can omit this callback. Committed ordinary saves are the durable
recovery path after process exit.

After End game, check for Android's answer when focus returns, on each
foreground button and on an idle timeout. Cancel can admit the button
that observes it once focus has returned and storage checks pass.
Buttons from before the dialog took focus or while the answer is pending
are discarded. Confirming End never sends the button to the guest.

Open game and File shortcut require a resumed, focused activity. Losing
either before Android dispatches the request cancels it, even if the
activity returns before the queued callback runs. A launched picker can
pause the activity and still deliver its result once. A shortcut never
accepts a picker result.
Activity replacement cancels a pending choice. The next request code
and the file identities for a consumed game and the last clean End
can pass to the successor. A late result cannot satisfy its first Open.
Stop accepting choices before teardown, but transfer the file identities
only after the worker finishes any End already in flight. A confirmed
Forget clears the matching offer to Remember before the shortcut can
appear empty in another activity. If the successor picks and cleanly
ends the same file again, that new offer survives a late Forget. Keeping
access still requires a separate Remember confirmation.

After a failed open, both file actions stay available for retry. In a
short window the player tightens the spacing and can omit the secondary
heading. Swipe the explanation to read any overflow. A new message starts
at the top.

Run `cargo test --locked -p pinch64-android --features game window_tests`
to check the stopped screen and interrupted touches with Slint's software
renderer on the host. The input test sends touch events with reused and
changed finger IDs. It runs the authored cartridge and checks port 1 replies
using the game session with a Vulkan renderer.
For a [device check](../../android/README.md#device-journey), use a
disposable authored game. With its save locked by another session, check
that opening it reports the failure. Rotate, read the explanation, try
both file actions and cancel. After returning from the system picker,
read the entire Open game label, including the last letter. Check that
committed progress is unchanged. Release the lock and retry the same
document.

The normalized cartridge digest selects the private `.sav` file for
the cartridge board. Independently, `AutoPak::at_launch` selects a
dedicated port 1 Controller Pak for `ControllerSave` or `PossibleSave`.
Some games need both, and a few only keep extras on the card. In each case
the game doesn't open if the card can't be opened or created. The `.mpk` holds the raw 32 KiB card. Its `.owner`
binds the digest and card ID using the desktop player's `GameCardOwner`
format. Only a new card gets a fresh serial. An interrupted creation
can finish binding an untouched, freshly formatted card without history.
Never guess the owner of a used card or replace a missing card.

Each medium has its own lock and `SaveHistory`. A missing primary with
surviving history blocks a blank start. If this build finds no cartridge
save board, existing cartridge progress or history for the same digest
blocks opening the game before card creation. The worker checks for this
conflict again on End and both dialog answers. A newly restored file or
history must remain intact, and the card can still save independently.
Before replacement and on both End decisions, the worker rechecks the
mount against disk, including the first cartridge write and the card's
owner record. A failure on one medium leaves the other eligible to save.
Storage errors retain the session for retry. This path never opens the
diagnostic `m1.state`.

Only a runnable game can continue a pending EEPROM or FlashRAM operation.
If boot was rejected before the first field, End must leave the guest
stopped even if the CPU can still execute its refusal loop. Cancel keeps
the pending operation. Only explicit discard can close the game with
that operation unfinished.

Android has no card repair UI. Keep the last mountable card on disk
while a guest update fails the ownership, format or note check. Such
an update breaks the count of consecutive unchanged requests for an
unsettled save. A completed save keeps its recovery protection. This
includes [Doom 64's unfinished note](../../docs/HARDWARE_RESEARCH.md#doom-64-us-revision-0).
For [Free64Doom v0.23](../../docs/HARDWARE_RESEARCH.md#free64doom-v023),
`PakActivity` also protects a temporary empty directory. Only guest
requests count toward settling a deletion. Cancel can resume a runnable
guest with its changes intact. Discarding the unfinished write requires
explicit confirmation. A mountable filesystem alone cannot prove that
every game's own save format is complete.

After a confirmed End the worker tells Android whether this game produced
a field and stayed runnable. Only then can the user opt into a
[file shortcut](../../android/README.md#file-shortcut). Android owns
the document grant and checks the exact bytes of the selected document.
Its `FileShortcut` holds the app-wide lock across publication, permission
changes and verification. The game APK and host JVM library provide two
[stateless JNI methods](src/shortcut/bridge.rs) on `ShortcutFile`.
They exchange the locator and source digest. Neither method touches a
resolver, reads the game or takes a handle to an activity.

[Shortcut storage](src/shortcut.rs) bounds `game.shortcut` to 64 KiB.
A missing file or exactly `No shortcut\n` means no remembered game.
Version 1 has a 44-byte padded Base64 SHA-256 of the remaining bytes
followed immediately by `1\n`, the source SHA-256 in the same encoding,
one LF and the verbatim UTF-8 URI. The writer adds no trailing newline.
The original reader counted the inner field in UTF-16 units. Only an
exact digest match can reopen a document. A bad checksum or malformed
record refuses access. Publication uses the same confirmation semantics
as `writePrivateFile`. Reopening still passes through ordinary game loading.

See the [build and device journey](../../android/README.md#optional-cartridge-player)
for the scope, checks and limitations.

## Building

The Android libraries are built by the app's Gradle build through
[cargo-ndk](https://github.com/bbqsrc/cargo-ndk); see
[`android/README.md`](../../android/README.md) for the toolchain, the checks
and what has and has not run.
