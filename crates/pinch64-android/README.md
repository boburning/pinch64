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
resampler, pacing and the lifetime lock for ordinary cartridge progress.
It publishes owned images through a single replaceable slot. The Slint
thread owns the window. Surface replacement cannot invalidate a borrowed
frame or force a second boot. Suspension clears input and host audio.
Only resumed, focused play with a surface advances the machine.

Open game and File shortcut require a resumed, focused activity. Losing
either before Android dispatches the request cancels it, even if the
activity returns before the queued callback runs. A launched picker can
pause the activity and still deliver its result once. A shortcut never
accepts a picker result.

The normalized cartridge digest selects the app-private `.sav` file.
This shares `SaveHistory` and the stable-write rule with the desktop
player. The worker checks the mounted bytes against disk before replacing
them and at End, including after confirmation. Errors retain the session
for retry. A game can start with an empty board only if both the save
and its recovery history are absent. The worker checks again before
the first write and on both End decisions. If history appears without
a primary, it leaves the copies untouched. This path never opens the
diagnostic `m1.state`.

After a confirmed End the worker tells Android whether this game produced
a field and stayed runnable. Only then can the user opt into a
[file shortcut](../../android/README.md#file-shortcut). Android owns
the document grant and stores the shortcut separately with
`writePrivateFile`. Reopening still passes through ordinary game loading.

See the [build and device journey](../../android/README.md#optional-cartridge-player)
for the scope, checks and limitations.

## Building

The Android libraries are built by the app's Gradle build through
[cargo-ndk](https://github.com/bbqsrc/cargo-ndk); see
[`android/README.md`](../../android/README.md) for the toolchain, the checks
and what has and has not run.
