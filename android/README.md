# Pinch64 on Android

The default build runs the M1 diagnostic. The [optional debug
player](#optional-cartridge-player) adds a Slint launcher for local cartridge
tests. Neither build is a qualified Android release.

## Diagnostic ownership

The Kotlin shell for the M1 direct-load diagnostic
([M1-04](https://github.com/boburning/pinch64/issues/24)). It loads a
diagnostic program, such as
[`cases/m1-input-video-audio/program.bin`](../cases/m1-input-video-audio/README.md),
runs one guest field per paced tick and draws each new scanout.

| Owner | Owns |
| --- | --- |
| `pinch64-core` (through [`pinch64-android`](../crates/pinch64-android/README.md)) | The guest machine, guest time and state contents. |
| `DiagnosticViewModel` | The native session: one handle at a time, every native call on one serial dispatcher, release when cleared. Program document reads and every status message. It survives configuration changes. |
| `MainActivity` | The `SurfaceView` and its surface (drawing only between `surfaceCreated` and `surfaceDestroyed`), padding for the system bars and display cutout (the app is drawn edge to edge), key and gamepad input, and the document picker. Fields run only while the activity is started (`repeatOnLifecycle(STARTED)`). |

Pacing is one field per nominal field period; if the schedule falls more than
four fields behind, it restarts instead of running a burst. This is the app's
own loop, not the host `Pacer`, which allows sixteen fields. When less than
a millisecond remains, the loop yields the serial dispatcher between fields
so queued state commands can finish even under sustained load. Guest time
never depends on host time.

- **Programs** are opened with the Storage Access Framework
  (`ACTION_OPEN_DOCUMENT`) and read through `ContentResolver`, so a document
  need not be a file. The view model owns the choice through the read and
  native load, including across rotation. A newer choice supersedes both.
  A late native result cannot displace the current session or report an
  error over a newer choice. The worker releases an obsolete handle before
  starting another native call. Reads stop at 4 MiB (the base RDRAM size). The core still
  validates what fits. On a device with no document picker (an Automated Test
  Device emulator image, for one), Open reports that in the status line; while
  the guest is halted or its scanout is not shown, the next field's status
  replaces it.
- **Video.** A scanout outside the diagnostic subset is not shown; the status
  line says why, and the previous frame stays until a new one is shown.
- **State** uses the shared envelope at `m1.state` in app-specific storage.
  The Android adapter recovers a legacy `AtomicFile` backup (`.bak`) before
  reading or writing. It leaves an uncommitted `.new` alone. A failed
  recovery stops the operation, including when both names point to
  the same file and the backup remains. The shared Rust writer stages and syncs
  the complete state before replacement. A failure before replacement
  preserves the original. If the directory sync fails after replacement,
  the app reports the unconfirmed save and asks for a retry.
  The save result remains visible beside a halt or scanout error
  until another command replaces it.
  A rejected state leaves the session unchanged. The slot is separate
  from cartridge progress and excluded from cloud backup and device transfer.
- **Input.** Gamepads use Android's standard layout: A, B, L2 as Z, Start,
  D-pad, L1, R1, the left stick (outside the device's dead zone), and the
  right stick as C buttons. A D-pad reported as hat axes, and L2 reported as a
  trigger axis, count as well. A keyboard uses the desktop's button keys (X,
  C, Z, Enter, T/F/G/H, A, S, I/K/J/L) by key code, so they follow the
  keyboard's layout rather than key positions (on AZERTY, A and Z are where
  QWERTY has Q and W, for example). Its arrow keys arrive as D-pad key codes, so here they
  press the D-pad, and a keyboard cannot move the stick. Everything held is
  released when the window loses focus.
- **Not provided:** audio output (each field's PCM is drained, not played),
  touch controls, settings, and recovery after process death.

## Building

The Android builds need the following tools.

- [JDK 17 through 27](https://docs.gradle.org/9.9.4/userguide/compatibility.html#java_runtime)
- The Rust toolchain from `rust-toolchain.toml` with the `aarch64-linux-android`
  and `x86_64-linux-android` targets
- [cargo-ndk](https://github.com/bbqsrc/cargo-ndk) at the [pinned version](../tools/ci/aux-tools.toml)
- An Android SDK with the platform, build tools and NDK listed in
  [Gradle's version catalog](gradle/libs.versions.toml)

Set `JAVA_HOME` to the JDK directory, or put `java` and `javac` on `PATH`.
Set `ANDROID_HOME` to the SDK root. If Android Studio already set
`sdk.dir` in `android/local.properties`, make sure it selects the same
SDK. The doctor checks the environment. Gradle resolves the actual build.

Installing the SDK components requires accepting the Android SDK License
Agreement. [DEPENDENCIES.md](../docs/DEPENDENCIES.md#toolchain-and-inputs-outside-cargo)
lists the exact inputs and download hosts.

```sh
cargo xtask setup android
cargo xtask doctor android
cd android
./gradlew assembleDebug
```

The `cargoNdk` task builds `libpinch64_android.so` for `arm64-v8a` and
`x86_64` with `cargo ndk -P 26 build --locked --release -p pinch64-android`,
and the APK packages them. It places Cargo intermediates and final libraries
in `app/build/cargo-ndk/target/`, under this checkout's Gradle build directory.

## Optional cartridge player

This local debug build adds a second launcher for the [early Android
proof](https://github.com/boburning/pinch64/issues/12). It shares the app
ID, data directory and signing identity with the diagnostic. Back up
important data before testing. Keep the existing signer and use a normal
update. Stop on a mismatch. Never uninstall or clear storage to make an
update work.

In addition to the requirements above, initialize the renderer submodule
in the checkout. The optional setup downloads the two [rust-skia release
assets](https://github.com/rust-skia/skia-binaries/releases) for the
`skia-bindings` version in Cargo.lock. It checks both new and cached inputs
against [skia.sha256](skia.sha256) before Gradle uses them.

```sh
git submodule update --init --depth 1 third_party/parallel-rdp-standalone
cargo xtask setup android --game
cd android
./gradlew --dependency-verification=strict -Ppinch64.game=true \
    :app:assembleDebug :app:testDebugUnitTest :app:lintDebug
```

Gradle checks both digests before calling Cargo. This build disables the
release variant. The default build still includes only the diagnostic.
Add the [host library property](#checks) to run the JNI tests. Without it
the host JNI tests are skipped.
For the authored guest tests run
`PINCH64_NATIVE_RSP=0 cargo test --locked -p pinch64-android --features game`
on a host with the [renderer prerequisites](../docs/DEPENDENCIES.md#toolchain-and-inputs-outside-cargo).
The variable gives an x86-64 host the default of an ARM64 device, so the
tests notice if the activity stops turning compiled RSP code on.

### Device journey

Use the [same exclusive lease and data precautions](#optional-usb-smoke-check)
for the whole batch. Check the installed bytes against the
[retained game APK](#check-a-revision-on-linux) and its reported SHA-256.
For a direct Gradle build, compare with this checkout's
`android/app/build/outputs/apk/debug/app-debug.apk` instead. Launch
`io.github.boburning.pinch64/.CartridgeActivity`. The diagnostic still
uses `.MainActivity`. The neutral smoke workflow normally builds its own
APK. Record which one you actually ran.

1. Cancel Open, retry and choose a **local raw cartridge** you may use.
   Open game uses temporary read access. Only a separate
   [File shortcut](#file-shortcut) action can keep that access.
   The app never writes to the source. Pipes, archives and clock
   cartridges are unsupported. See [document access](#cartridge-document-access)
   for the byte limit and refusal checks. The shared loader still validates
   the image, normalizes byte order and chooses launch hardware.
2. Record a named scene and a repeatable input with an observable result.
   Touch one control at a time. Arrows move the stick. A, B, Z and Start
   cover the initial route. Check actual sound by [listening or assessing
   the real output](../docs/TESTING.md#compatibility-evidence-levels).
   If sound breaks up, [check the speaker signal](#check-the-speaker-signal).
   Write counts cannot establish audibility.
3. Press Home during play and return. Compare the suspension and resume
   ticks and verify that input works afterwards. Look for both loss and
   recreation of the surface. Also rotate and check the controls and
   image. A resize alone does not demonstrate a new surface.
4. Change something specific, use the game's own save and wait for it to
   finish. Use End game or Back and cancel once. Then confirm End and
   require “Game closed.” A storage error retains the session for retry.
   Once the destination is repaired, retry End and choose Cancel to
   continue a runnable game. Both actions recheck storage.
   An EEPROM or FlashRAM operation normally needs more foreground play.
   A rejected boot, guest halt or failed picture reader can prevent it
   from finishing. In those cases, or with an incomplete Controller Pak
   update or a write to cartridge SRAM in flight, End requires explicit
   confirmation to discard the unfinished part. Choose Cancel to let a
   runnable game finish saving. SRAM transfers can span several fields.
   Already written buffers stay committed and the game may be unable to
   load a partial save. Reading SRAM does not trigger this warning.
5. After a clean End, stop the app, verify process exit, start a fresh
   process and select the document again. Check the saved change through
   ordinary in-game loading. Keep saves, captures and private inputs out
   of public evidence. Restore temporary settings and remove staged copies.

The player mounts a game's own Controller Pak in port 1 when the shared
launch policy recommends it, including for games with no cartridge save.
Cartridge saves and cards are independent. Keep the
[card, owner record and history](../crates/pinch64-android/README.md#optional-cartridge-session)
together. This build has no manual card selection, recovery UI, other
accessories, in-game diagnostic snapshots or process-death recovery.
Use the APK only with isolated test progress.

### Check the speaker signal

Some Android 17 builds expose a [power meter](https://android.googlesource.com/platform/frameworks/av/+/refs/tags/android-17.0.0_r1/media/libaudiohal/impl/StreamPowerLog.h#71)
on the speaker output stream. Use it to check whether the game signal
reaches Android's audio hardware interface. The meter cannot tell
whether the loudspeaker made sound or how it sounded.

1. Hold the [device lease](#optional-usb-smoke-check). Leave the volume
   unchanged. In the selected USB shell, take pairs of `dumpsys audio`
   and `dumpsys media.audio_flinger` readings a few seconds apart.
   Bracket each reading with the phone's wall time and uptime. Reject
   clock jumps. Keep diagnostics private and report only aggregate results.
2. Choose a steady scene and let touch sounds drain. Leave the phone
   untouched throughout each pair of readings. The speaker stream is
   shared. Snapshots and playback history can miss brief sounds,
   including [system effects](https://android.googlesource.com/platform/frameworks/base/+/refs/tags/android-17.0.0_r1/services/core/java/com/android/server/audio/AudioService.java#2181).
   Discard intervals with any known competing sound or interruption.
   Check the playback history and match the game's PID, UID, session
   and port to the sole active track. Require unmuted playback, stable
   gain and a speaker-only route. Check that writes and frames advance
   on the same output thread. After Home and return, identify the track
   again before comparing levels.
3. Under that thread's `Hal stream dump`, use only fresh timestamped rows
   of the 50 ms [signal power history](https://android.googlesource.com/platform/system/media/+/refs/tags/android-17.0.0_r1/audio_utils/PowerLog.cpp#59)
   from the second reading. Keep row timestamps inside the gap between
   readings, leaving room for up to ten values per row. Ignore the graph,
   sums and overlapping one-second history. Android compresses silence.
   Entry counts cannot measure continuous playback.
4. Compare the changing levels in dBFS with idle, background and closed
   readings after audio drains. Expect no active tracks or fresh
   speaker signal in those controls. Missing or ambiguous evidence is
   inconclusive. Measure speed and underruns in a separate undisturbed
   interval as in [Reading a run](#reading-a-run).

For a positive control, the [two-save probe](#check-both-ordinary-saves)
feeds a [constant stereo pair](../crates/pinch64-desktop/examples/player-probe.rs)
of 1/8 and 1/4 full scale. Its mean power is −14.1 dBFS before gain.
Allow for mixer gain when checking for a steady level.

### Check both ordinary saves

Generate the public [player probe](../docs/TESTING.md#authored-player-probe) in a
fresh directory. In a copy of `fill-input.z64`, set the five bytes at
offset `0x3b` to `4e 50 34 45 00`. This selects an SRAM board and the
port 1 card recommendation without changing the guest program. Use that
copy in the device journey above. With a fresh profile, expect the
following big-endian word at offset 0 in `<digest>.sav` and byte at
`0x7fe0` in `<digest>.mpk`. Read the app's private files through
`run-as` on the debug package. Use the SHA-256 of the big-endian copy.

| Step | SRAM | Controller Pak |
| --- | ---: | ---: |
| First boot | 0 | 1 |
| Press and release B | 1 | 1 |
| Press and release Z | 1 | 2 |
| Home and return | 1 | 2 |
| End, stop the process and cold open | 2 | 3 |

The owner record and card ID must stay fixed. The original probe uses
only SRAM. Never edit an existing game or save to prepare this check.

### Replacing the game activity

Test a [configuration handoff](../crates/pinch64-android/README.md)
separately from Home and return. Use the [device lease](#optional-usb-smoke-check),
an isolated debug profile and the [two-save probe](#check-both-ordinary-saves).
In a local test build, call [`recreate()`](https://developer.android.com/reference/android/app/Activity#recreate())
on the main thread. Verify distinct activities, configuration teardown
and the same process. A surface change alone is insufficient.

* During play require one boot, both save locks still held, resumption
  at the suspension tick and new pictures, audio delivery and input.
  Check before any Home, Back or dialog interaction. Android can retain
  a focused window without sending another focus change. Repeat with an
  End dialog open. Confirm that the game waits for actual focus and
  that the old dialog or button cannot end or control it.
* Exercise a real failed save. Only for this disposable card, preserve
  its exact owner record privately, move it aside and press Z. Check
  for the Pak error and unchanged primary files. Always restore the same
  record without overwriting a changed destination. Retry End and choose
  Cancel. Only the Pak counter should advance, exactly once.
* Repeat with the activity replaced **before** repair. Require the same
  error and both locks. The game must stay stopped until retry. Repair
  and repeat the checks above. Confirm End, check lock release and cold
  open. Verify both boot increments, retained progress and card identity.
* In a separate run, make the new activity fail before claiming the
  incoming worker. Check that teardown performs the final progress
  check once, releases both locks and permits a cold open. A successful
  replacement must never trigger that fallback for its claimed worker.

This checks a live handoff when Android supplies it. It cannot recover
uncommitted changes after process death.

#### With the ordinary game APK

An [app language change](https://developer.android.com/reference/android/app/LocaleManager#setApplicationLocales(android.os.LocaleList))
can also make Android replace the activity during play. This tests the
installed debug APK without a call to `recreate()`. The override persists.
Keep the lease through restoration, even on failure.

1. Use an isolated test profile on Android 13 or later. In the leased
   device shell, check `cmd locale -h` for both commands and the reset
   syntax. Set `pkg=io.github.boburning.pinch64` and `u=$(am get-current-user)`.
   Verify the test user and record the system languages. Run
   `cmd locale get-app-locales "$pkg" --user "$u"`.
   Proceed only with an empty app list and a test language different
   from the system languages. Leave existing preferences alone.
2. Open the two-save probe through the picker. Note both counters after
   boot. Compare Home and return separately. Start an
   [app trace](#tracing-game-controls). Record the PID and `Local Activity`
   from `dumpsys activity "$pkg/.CartridgeActivity"`.
3. With the game focused, run
   `cmd locale set-app-locales "$pkg" --user "$u" --locales en-GB`
   if British English is the chosen test language. Read the override back.
   Check the handoff below, then press and release B once. Only SRAM
   should advance.
4. Even if a check failed, recheck the user and override. Only for the
   same test user and test override, run
   `cmd locale set-app-locales "$pkg" --user "$u"` without a language.
   Never overwrite an unexpected value. Verify an empty app list and
   unchanged system languages. On a successful run, check the second
   handoff, then press and release Z once. Only the Pak should advance.

For each change, look for `wm_on_destroy_called` and `wm_on_create_called`
for `CartridgeActivity` in the process's events log. Require the same PID,
a different `Local Activity`, surface loss and return, and one worker
thread handling commands across the change. The task and activity record
can stay the same. Match the `suspended`, `reattached` and next
`playing=true` ticks. Verify both probe locks, unchanged counters before
input, fresh pictures and resumed audio delivery. A language change
without replacement leaves this check open.

End normally and verify lock release. Repeat with a
[known game scene](#device-journey) and a game-specific input. Check
the guest response, actual sound and committed progress separately.

### Cartridge document access

Open requires a picker result with read permission. The activity checks
the [URI grant](https://developer.android.com/reference/android/content/Context#checkUriPermission(android.net.Uri,%20int,%20int,%20int))
before opening and after closing the read-only descriptor. The worker
receives no cartridge on refusal. Choose the file again to retry.

The [asset](https://developer.android.com/reference/android/content/res/AssetFileDescriptor)
must be a seekable regular file or a declared slice within one. The
smaller of 64 MiB and a quarter of the app heap limit bounds the selected
bytes. Positional reads start at the asset offset regardless of the
provider's cursor. They stop at its declared end. For an unknown length
the asset must start at zero and reach the file's measured end.
Open rejects early EOF and out-of-bounds ranges. It compares file size,
modification time and metadata change time before and after reading.
Timestamps have only second precision on API 26. These checks cannot guarantee an immutable
source. Cancellation covers descriptor opening and is checked between
reads. A provider can still stall an individual system call.

For a device check use a fresh copy of an authored cartridge through
DocumentsUI. Check Cancel, an over-limit file and a successful retry.
Verify the grant while reading, unchanged source and progress on refusal,
and no new persisted permission. Separately test the reader with a regular
descriptor positioned eight bytes into the file. An unknown-length asset
must still return the whole file. Declare a slice at offset 32 with length
64 and require only bytes 32 through 95. Declare a length 256 bytes longer
than the file and require refusal even when the prefix is itself a game.
These descriptor checks do not establish provider grant revocation.

### File shortcut

After playing a game and confirming End, choose **File shortcut** from
Home, then **Remember**. This is optional. It needs a picker that offers
[persistable access](https://developer.android.com/training/data-storage/shared/documents-files#persist-permissions).
Shortcuts require a single document with a plain provider authority.
Android [separates the source user](https://github.com/aosp-mirror/platform_frameworks_base/blob/master/core/java/android/content/ContentProvider.java#L2714-L2725)
from the URI. A profile ID or encoded authority could prevent matching
the persisted grant on Forget. Ordinary Open remains available for these
documents. Escaped document IDs in the path are fine. The URI must round
trip through UTF-8. A Java string with an unpaired surrogate cannot
identify a persistent grant reliably.

The app rereads the document and requests persistent read access only
for that file. It keeps one URI and the SHA-256 of the selected bytes
in private storage excluded from backup. It saves no game image or
running session there. Ordinary Open never replaces a shortcut.

Choose **File shortcut → Open** after a cold start. The app checks the
persisted permission and rejects changed content before sending any
bytes to the game worker. The shared loader still identifies the
normalized game and selects its progress.

**File shortcut → Forget** releases the shortcut's persisted permission
and removes the entry. Android can keep temporary picker access until
the activity finishes. Game saves stay on the device. Moving a file
back may leave the grant revoked. To replace a shortcut after a move,
lost access or changed content, first Forget the old entry. Then use
**Open game** to select the file again.

The app records the shortcut before taking the grant and releases the
grant before clearing the record. An interruption can leave an entry
without access. Forget that entry before remembering another file.
An unreadable record blocks shortcut changes. Ordinary Open still works.
The [Rust storage adapter](../crates/pinch64-android/src/shortcut.rs)
reads the existing record and publishes changes through the same writer as
diagnostic state. An activity never hands Rust its grant or a resolver.
Kotlin serializes permission changes across activities and checks
cancellation before each irreversible permission call.

For a device check use a fresh disposable document and an isolated
profile. Check that Cancel and a failed Open cannot create a shortcut.
After a clean End, cancel Remember once, then confirm. Verify exactly
one new persisted read permission and no persisted write access. Check
the same entry and progress after process exit and an in-place debug
APK update. Open it through the shortcut and verify progress in the
game. End, Forget and check the previous grant inventory and save bytes
after process exit.

Separately remember a disposable copy. With the grant still present,
substitute a different valid cartridge at the same URI. Require a
changed-file refusal. Restore the test bytes, then move the document
aside and check that a missing document or revoked permission also
keeps the player at Home. Verify no progress changes on either refusal.
Restore the copy, check the grant again, Forget the entry and retry
through the picker. Never remove existing user grants to prepare these
checks. Android's reported permissions across app processes do not
qualify abrupt device power loss.

### Losing read access while the file is open

Open can reject a moved file before reading any bytes. To test the
grant check **after close**, hold the [device lease](#optional-usb-smoke-check)
and use a fresh copy of the [two-save probe](#check-both-ordinary-saves).
Start with an isolated debug profile with no shortcut or existing grants.
Pick the file, End and Remember. Stop the idle app. Android can keep
temporary access even after a
[release](https://developer.android.com/reference/android/content/ContentResolver#releasePersistableUriPermission(android.net.Uri,%20int)).

Use a local observation build for two cold **File shortcut → Open**
attempts. Keep the APK, document and bytes fixed. Observe successful
`Os.pread` calls in [readCartridge](app/src/game/kotlin/io/github/boburning/pinch64/DocumentChoice.kt),
the digest after close and the final selection. Keep logs and URIs private.

1. With access intact, verify multiple reads, the complete digest and
   an actual game start. End, record both saves and stop the idle app.
2. Arm a one-shot call to `AndroidFileGrants.releaseRead` for the new
   shortcut only. Verify the record's exact URI and saved probe digest
   and the sole persisted read-only grant when arming and again after
   the first successful chunk. Stop on any mismatch. Release that grant
   before the next read. Check both the persisted list and
   `checkUriPermission` before and after release. Require loss of both.
3. If the descriptor stays readable, require the remaining chunks and
   matching digest after close. The selection must contain no bytes.
   Check for “Read access lost” at Home and no game start. A read error
   alone cannot show rejection of a complete result.
4. Check refusal again after a cold start, then Forget. After each
   refusal and Forget, compare the source, saves, retained generations
   and card identity with the control. Restore the ordinary debug build
   in place. Retry with **Open game**, verify both counters advance once
   and End. After exit, check the original grant inventory and remove
   only the disposable copy.

### Reading a run

For the [developer shader comparison](../crates/pinch64-rdp/generated/README.md#android-developer-comparison),
prefix the game Gradle command with `PINCH64_ANDROID_SHADER_TRIAL=1`.
Record the bank SHA-256 at open. Unset the variable and rebuild to
return to the usual bank.

For the [ARM64 command comparison](../docs/DEPENDENCIES.md#parallel-rdp-integration),
set `PINCH64_ANDROID_DIRECT_TRIAL=1` for the same build. Either bank
works. Record the native digest and check the private process log for
`Pinch64 Android command trial direct=1 ring=0 timeline=1` at open.
Leave `PARALLEL_RDP_SINGLE_THREADED_COMMAND` unset in the app process.
Unset the build variable and rebuild for the usual worker. Check that
the digest returns to its original value for that bank and that the
trial message disappears. The x86-64 library ignores this switch.

For the [ARM64 rasterizer comparison](../crates/pinch64-rdp/generated/README.md#check-the-android-rasterizer-trial),
keep the developer shader bank selected on both sides. Hold the command
setting fixed. Add `PINCH64_ANDROID_LITERAL_TRIAL=1` to one build. Only
the ARM64 Android storage32 build reads it. That build rejects the switch
without the trial bank. Expect a different native digest with the same
bank digest. On the Adreno build below at 1×, look for
`Pinch64 Android literal trial created rasterizer pipeline.` in the
private Granite log. Its `monotonic_ns` value uses Android’s monotonic
clock. A draw can use a different pipeline. Record warnings. Unset just
this switch and rebuild. Check that the original native digest returns
and the trial messages disappear for the same workload. Include the
first draw, subsequent play and End when comparing stalls.

In a private, process-filtered log, record the exact revision, APK digest,
ABI, page size, OS, driver and renderer profile at open. The Android window
uses Slint and Skia. The guest uses the host renderer on the system Vulkan
driver, including the [32-bit storage fallback](../crates/pinch64-rdp/generated/README.md#android-storage32)
where selected. This path asks for the [base runtime](../docs/DECISIONS.md#d34-delivery-boundaries)
from its first field. On the [tested Adreno
640 driver](../docs/DEPENDENCIES.md#parallel-rdp-integration), check for
`async_fallback`. A cold draw can use a specialization while the generic
rasterizer compiles. Measure controls before, during and after the first
draw. It can still wait for specialization, and closing waits for any
compilation already running.

The opening line reports the requested engine and whether the session
enables compiled RSP code. Confirm End after playing. On the `closed`
line, `engine` identifies the active engine at close. A positive
`rsp_segment_calls` count shows that generated scalar RSP code ran
during this session. The count includes discarded run-ahead. It cannot
measure retired guest instructions or identify which fields used the
code. Vector-only blocks can leave the count at zero.

For a control, run `cargo xtask roms DIR` on the host. Open
[`compute.z64` and `rsp-compute.z64`](../tools/bench/README.md#cartridges)
separately. Wait for several fields and confirm End each time.
With compiled RSP enabled and working, expect zero scalar calls for
the first and a positive count for the second. Neither tests game audio.

For consecutive uninterrupted `Pinch64` reports, check that tick ranges
join. Divide their total tick delta by 93,750,000 and by the sum of
`wall_ms` in seconds. The intervals include pacing. They exclude boot
setup, suspension and save confirmation. Report VI fields, scanouts, Slint
submissions, actual presentations and distinct game frames separately.
`scanouts` counts completed nonempty images accepted by the window slot.
`submitted` counts Slint image updates, including clears. Both can cross
report boundaries. A newer image can replace a waiting one. Several fields
may contain the same picture. Check `AudioTrack` routes, playback-head
movement, short writes and underrun deltas within one track. Record
capture and input overhead, power, thermal status and process memory.

### Game audio interruptions

When a nonblocking write returns
[`ERROR_DEAD_OBJECT`](https://developer.android.com/reference/android/media/AudioTrack#ERROR_DEAD_OBJECT),
the game worker releases the invalid track. While the activity is resumed
and still holds the same audio focus request, it can open one replacement
per activation. The worker drops the failed buffer. Earlier short writes
keep their accepted frame counts. Check for `AudioTrack invalidated` and
a fresh set of track counters starting with the next buffer. A transient
focus interruption pauses and flushes the track. Regaining focus does
not renew the retry.

If the replacement fails or another write error stops audio, return to
the app to retry. Check that play continued and that the resume tick
matches the suspension tick. A route change can leave the same track
working. Record whether Android actually invalidated it. In a separate
development build, a one-shot simulated write result can exercise this
path without disturbing other audio clients. Identify any such injection
and repeat ordinary playback on the unmodified build.

### Tracing game controls

With the [device lease](#optional-usb-smoke-check), record a short, private
[Android app trace](https://perfetto.dev/docs/data-sources/atrace) for
`io.github.boburning.pinch64`. Check that no one else is tracing. For
example, pass this text config to `perfetto --txt -c - -o -` through the
selected USB shell and save stdout locally. Let the recording finish and
check that tracing stopped. Keep the raw trace off Git and public reports.

```text
buffers { size_kb: 4096 fill_policy: DISCARD }
data_sources {
  config {
    name: "linux.ftrace"
    ftrace_config {
      atrace_apps: "io.github.boburning.pinch64"
      ftrace_events: "ftrace/print"
    }
  }
}
duration_ms: 20000
```

Set the interaction budget before the run. Start at rest, then repeat
taps during startup and try **Home** or **End game**. Test again once the
game is drawing. Include Cancel, confirmed End and input just after
dismissal. Check the same progress after reopening. Record focus or output
changes separately when available. Use complete intervals without dropped
events. Trace capture has a cost.

* Pair the starts of `Pinch64.post.*` and `Pinch64.handle.*` in order.
  One Slint thread sends to one worker. Require matching command kinds,
  count the peak outstanding posts and check they drain. This measures
  handoff including scheduling. It excludes touch delivery before Slint
  and does not show when the guest polls a button.
* Compare overlapping `Pinch64.request` sections. `field` includes synchronous
  work and drawing submission. `readPicture` on the reader includes waiting
  for pixels and copying them. It can overlap the next request. On the
  worker, `handOffPicture` can wait for the previous read to finish.
  `save` covers the save check and any commit. `play` includes
  JNI and the audio write. For each `audio.*` operation, the gap to the
  nested `audio.locked` includes monitor acquisition and scheduling.
* Check `onPause` on the Android thread independently of the Slint
  `post.suspend`. Focus or surface loss can arrive first. Measure through
  `pause` on the worker and match suspended and resumed guest ticks.
  For End, measure through the return of `prompt` (dialog show, before
  any guarantee of presentation). From `dismiss` measure separately to
  `decision` and, on close, the end of `retire`, which includes dropping
  the game. The `closed` log precedes that drop.

For the [two-save probe](#check-both-ordinary-saves), note both counts
after boot. Cancel End, then press and release B once as soon as the game
regains focus. Repeat with a delayed press as a control. Each press should
add one to SRAM and leave the Pak count unchanged. Check the trace for
`post.button` after `post.resume` within 80 ms of the latter. A touch
absorbed by Android during the window animation cannot exercise this case.
If testing with **Window animation scale** off, record and restore the
previous setting under the same lease. Also send repeated A taps after
Cancel and after confirmed End. A ready `decision` should proceed without
waiting for taps to stop. Confirmed End must retire once. Verify both
counts again after exit.

## Updating Gradle dependencies

Gradle locks the resolved build-plugin classpath and the app's compile, runtime,
lint and test configurations. Ordinary builds use the checked-in lockfiles.
Run from `android/` with the installed SDK and NDK:

```sh
./gradlew buildEnvironment :app:dependencies :app:assembleDebug :app:assembleRelease \
    :app:testDebugUnitTest :app:lintDebug --write-locks
```

Building, testing and running lint resolve configurations AGP creates during
task execution. For a narrowly scoped update, replace `--write-locks` with
`--update-locks 'group:module,group:module'` using the affected coordinates.
Include aligned transitives when an updated version requires them. For example,
the coroutines runtime and test libraries can require a new Kotlin standard
library on the same classpaths. Review the lockfile diff and check the
resolved classpaths before accepting additional changes. Use Gradle's
`dependencyInsight` on `debugRuntimeClasspath`,
`releaseRuntimeClasspath`, and `debugUnitTestRuntimeClasspath` to confirm that
the APK and JVM tests use the same coroutines runtime. When updating the
wrapper, verify the distribution and committed wrapper JAR against Gradle's
[published release checksums](https://gradle.org/release-checksums/).

When Renovate reports an artifact regeneration failure, inspect its log. A
registry rate limit can stop Gradle before it reaches any Android task. In a
separate checkout of the proposed update, use the command above with the
project SDK and NDK and the [metadata-writing flag below](#verifying-artifacts).
An already populated Gradle cache can regenerate the candidate locks and
checksums offline if all candidate inputs are present. Keep the artifact
failure visible until the locks and hashes have been reviewed and strict
validation passes.
[Gradle dependency locking](https://docs.gradle.org/current/userguide/dependency_locking.html)

### Verifying artifacts

Gradle checks SHA-256 for downloaded build plugins, dependencies, and
resolution metadata. When updating dependencies, append
`--write-verification-metadata sha256` to the update command to generate
candidate entries. Confirm new hashes against a publisher's SHA-256 or SHA-512,
a publisher signature with a known trusted key, or bytes from an independently
trusted archive. Record the source in each checksum's `origin` field. Review
bot-generated checksums the same way.

When AGP changes its selected AAPT2 version, verify the `linux`, `windows`, and
`osx` classifier JARs for that exact version. Run the metadata-generation build
on each host, or resolve the three explicit classifiers and add their reviewed
publisher checksums to the artifact entries. A local build selects its host's
JAR. Rerun the locked APK builds, JVM tests and `:app:lintDebug` in strict mode
without the metadata-writing flag.
[Gradle dependency verification](https://docs.gradle.org/current/userguide/dependency_verification.html)

The initial records use publisher checksums or Gradle module metadata,
Google Cloud's Maven Central mirror, and the AndroidX prebuilts at
`5acb50e3bc4b36b9a50b4828d7fc32bfca328228`. For four older AndroidX POMs,
Google Maven and Aliyun's Google Maven mirror agree on the bytes. Their
canonical Maven models match the AndroidX archive after XML formatting and
comments are discarded. The AAPT2 entries cover Linux, Windows, and macOS.
[Google Cloud's Maven Central mirror example](https://maven-central.storage-download.googleapis.com/maven2/junit/junit/4.13.2/junit-4.13.2.pom)
· [Aliyun's Maven mirrors](https://developer.aliyun.com/mvn/guide)
· [AndroidX prebuilts](https://android.googlesource.com/platform/prebuilts/androidx/internal/+/5acb50e3bc4b36b9a50b4828d7fc32bfca328228)

## Checks

### Check a revision on Linux

Run this local check for changes to the Android adapter, its Kotlin or
Rust interfaces, or the inputs to either APK. Include changes to the
shared machine, cartridge session, renderer, save handling, toolchain,
dependency locks and verification metadata that can reach Android. When
unsure, run both configurations with the same command. The check needs
neither a phone nor an emulator. PC CI remains independent.

Use a clean, trusted Linux x86-64 checkout with the pinned Rust toolchain
and `ANDROID_HOME`. Prepare the [build tools](#building) including SDK build
tools 36.0.0, the [renderer and both Skia archives](#optional-cartridge-player)
and the pinned Gradle distribution first. Use an isolated development
profile with verified Gradle and Cargo inputs already cached. The wrapper
can fetch its distribution before Gradle processes offline options.
From the repository root run

```sh
cargo test --locked --profile dev -p pinch64-android-tools
cargo xtask android check "$(git rev-parse HEAD)"
```

The second command checks the revision before and after the run. It builds
the Linux JNI library, then runs strict offline Gradle builds with output
caching disabled in fresh temporary directories under `android/app/build`.
It leaves the normal APK outputs alone. For each debug configuration,
it runs lint and the JVM suite including the host JNI tests below.
It checks the recorded test names so filtered reports cannot silently
lose coverage. Review changes to the
[case list](../crates/pinch64-android-tools/src/check/cases.txt) and
[JNI exports](../crates/pinch64-android-tools/src/check/jni.txt) when
adding, renaming or retiring cases and methods.
It checks the diagnostic debug and unsigned release APKs and the game
debug APK for the expected launchers, ARM64 and x86-64 libraries and
exports, and [16 KiB ZIP and ELF alignment](https://developer.android.com/guide/practices/page-sizes).

To keep the game debug APK for the [device journey](#device-journey),
add `--game-apk FILE` to the check. Choose a new name in an existing
private directory outside the checkout. For example, from the same root

```sh
cargo xtask android check "$(git rev-parse HEAD)" --game-apk "$HOME/pinch64-game.apk"
```

Wait for success and compare the file's SHA-256 with
`game.debug.apk_sha256` in the JSON. The check copies the finished
package and publishes it after cleanup and the final revision check.
It refuses to replace an existing file or link. Copying a temporary
Gradle output during the build can pick up an unsigned package.
Without the option the check keeps no APK. Neither form installs one.

Keep the exit status and JSON on standard output with the verification
evidence outside the checkout. Build logs go to standard error. Require
exit 0 and `"outcome": "pass"` for the intended commit. Missing tools,
absent reports, skipped tests and failed commands leave the check
incomplete or failed. Record the revision, APK and per-ABI hashes, lint
results, JVM counts and JNI cases that ran. This covers packaging and
Linux execution. Device behavior and 16 KiB runtime coverage need
separate checks. For dependency changes also follow the
[toolchain checks](https://github.com/boburning/pinch64/issues/12#issuecomment-7784582029)
and [Skia input review](../docs/DEPENDENCIES.md#android-cartridge-player).

### Individual checks

- **Rust (no Android SDK needed).**
  - `cargo test -p pinch64-android` checks the adapter logic:
    - the README pictures as opaque ARGB;
    - buffer-size refusal;
    - restore continuation;
    - rejected states;
    - reset and restore forgetting the last field's frame and PCM, and a stopped guest running again (from the start after a reset, from the saved point after a restore).
  - `pinch64-desktop`'s `tests/replay.rs` replays the recorded M1 sequence through the adapter's `Instance` and compares it field by field with the desktop and libretro adapters, fresh and after restoring each adapter's state.
  - `PINCH64_NATIVE_RSP=0 cargo test --locked -p pinch64-android --features game --lib` also
    checks the cartridge adapter. Use a working Vulkan driver. On Linux
    the suite requires a temporary directory that allows hard links.
    Android can deny hard links even between two private test files.
    On that target only, the hard-link alias case is opt-in. Run it with
    `--ignored refuse_a_hard_link_between_the_card_and_cartridge_save`
    on a supporting filesystem. Report missing coverage. The symbolic
    link, replaced lock and save publication checks run independently.
- **JVM unit tests** (`./gradlew testDebugUnitTest`):
  - the controller mapping, including hat axes, the trigger and clearing;
  - bounded document reads;
  - the lifecycle owner's release, pacing, halt, scanout, picker and state
    rules against a recording session. Tests block a native load, then
    choose another document or clear the owner before the load returns.
    They check which session receives the next command, the visible error
    and the order and count of releases.
  - legacy slot recovery, uncertain entries and uncommitted stages in a
    temporary directory.
- **The real JNI library on the host JVM.** Set the `pinch64.hostLibrary` property to a host build of the library:

  ```sh
  cargo build -p pinch64-android
  cd android
  ./gradlew testDebugUnitTest -Ppinch64.hostLibrary=$PWD/../target/debug/libpinch64_android.so
  ```

  `NativeLibraryTest` exercises the README pictures, a restored state's
  continuation, handle release and rejections including the null handle.
  It blocks the shared writer's stage, checks the original bytes and
  retries through the real JNI method. Add `-Ppinch64.game=true` to
  the Gradle command to exercise `ShortcutStorageTest`. It checks the
  original record bytes, interrupted or invalid records, Unicode and
  permission ordering through the host library. The grant, cancellation,
  and stale callback tests also run without JNI. Without the property
  the host library tests are reported as skipped. Android requires a
  separate run.

## Optional USB smoke check

Use one trusted Linux account and distribution as the device executor for
all agents and worktrees. Use a dedicated, unlocked ARM64 test phone with
English Android DocumentsUI. Keep it awake, leave the controls neutral and
avoid interacting with it during the check. Authorize the local Linux SDK
ADB server and put the exact USB serial alone in the private file
`~/.config/pinch64/android-serial` (mode 600). From a trusted clean
checkout with the SDK configured
and the build dependencies cached, run

```sh
cargo test --locked --profile dev -p pinch64-android-tools smoke::
cargo xtask android smoke "$(git rev-parse HEAD)"
```

For a separate local ADB server add `--port` with its port number. For a
requested revision pass that full commit ID instead of resolving HEAD.
Never run unreviewed remote code on the device executor.

The helper takes a nonblocking lease on
`~/.local/state/pinch64/android-device.lock`, runs Gradle with `--offline` and checks
the installed APK against the build's SHA-256. If missing or different, it
installs the debug APK and verifies it again. Use `--reinstall` to exercise
installation even when the digest matches. Large transfers stalled over
forwarded USB, so the helper sends 48 KiB chunks, checks the staged APK
before calling Android's package manager and removes the temporary APK.
It stages a unique copy
of the public program in Downloads. It opens that file through the picker,
checks the running app's native loader log and samples the four quadrant
centers in the 4:3 image. It stops the app and removes its temporary copy
before releasing the lease. It leaves the APK installed and preserves app
data. Wrapper bootstrap and Cargo have their own network settings.
Use the same lease for manual work. No automatic reconnect or hardware
CI check is required.

The printed directory name is under `~/.local/state/pinch64/`. Keep the
result JSON, loader excerpt and screenshot private. Report only reviewed,
non-identifying observations. Exit 0 requires an ARM64 load and black, red,
green and blue in reading order within four sRGB levels per channel
(allowing display profile rounding). Exit 1 indicates a different ABI or
picture, guest halt or rejected scanout. Exit 2 means unavailable, including a
busy lease, timeout, missing loader evidence or incompatible picker.
The helper decodes screenshots and converts embedded ICC profiles to sRGB
with the locked `png` and `moxcms` crates. Unsupported images also return 2.
Check the device after an interrupted
transfer or cleanup error before running again. A pending cleanup record lists
the temporary filename. A confirmed failure survives a cleanup error.

### Foreground state controls

The neutral check above stops the app without touching the save slot.
To check state commands separately, hold the same device lease throughout.
Stop the app before inspecting its private `files/` directory with `run-as`.
Skip the test if a legacy `m1.state.bak`, `m1.state.new`, an unfinished
`.partial` stage or an uncertain slot is present. Keep a private backup of
any `m1.state` and verify its digest
before replacing it. After the test, stop the app, restore the original
and verify its digest, or remove only the test save if the slot was empty.
If cleanup is interrupted, retain the backup until recovery is verified.

1. Open the public M1 program with neutral input. Keep the activity in the
   foreground. Save a fresh state and retain a copy. Check each command's
   status and completion within a bounded interval, for example six seconds
   including UI observation.
2. Hold X (controller A) across Reset and the first new field. Release it
   and save again. Decode each copy using `pinch64_host::Session::restore_state`
   with the same program. Read the [fixture's first response](../cases/m1-input-video-audio/README.md)
   at RDRAM `0x2000` with `machine().read_rdram_for_host`. Its big-endian
   word changes from `01040100` to `01040180` and stays latched after release.
3. Put the first copy back in the slot. Hold X through Load state and
   the next field, then release it and save again. An ignored Load or a
   fresh reset would leave `01040180`. Check that the first response
   returned to `01040100` and guest time advanced beyond the loaded
   snapshot. Repeat before testing rotation and Home/return separately.
   A status change or static picture alone cannot demonstrate restored
   execution.

For a controlled refusal only after setting aside the original, save a
test state and record its digest. Create a new empty directory at the
unused `files/m1.state.partial` staging name. Run Save again. Require a
failure notice and the same digest for the test state. Remove only that
empty directory with `rmdir`, retry Save and verify the updated state.
Stop the app and restore the original as above. This tests a failure
before replacement. It does not simulate a directory sync failure or
process death.

## Android evidence and limits

- The [early game journeys](https://github.com/boburning/pinch64/issues/12#issuecomment-8176256278)
  cover one ARM64 device and system driver. They include a real document
  selection, rendered play, touch input, surface loss and return, retained
  cartridge saves and cold reopening. They ran on the exact machine, below real
  time with frequent audio underruns. The linked evidence separates speaker
  routing from listening, and VI fields from actual presentations.
- The game activity asks for the base runtime since an [in-app comparison](https://github.com/boburning/pinch64/issues/12#issuecomment-8239737010)
  on the same phone. Four games gave the expected states and saves and ran
  1.3 to 2.2 times as fast as on the exact machine, still at 0.26 to 0.63
  times console speed. That run was at `4966edba`. RSP blocks are
  compiled and found differently since. The same four games then gave equal
  results on x86-64 and an emulated ARM64 processor over 600 fields each,
  without drawing. That was not timed on the phone. RSP code is compiled on
  Android 10 and later where the kernel offers `membarrier`, and interpreted
  otherwise. Tick counts from earlier journeys do not compare.
- On a physical ARM64 phone running Android 17 (API 37, 4 KB pages), the
  debug build at `d217580841d0637070fd8c32c2042ad0b56b6d90` loaded the
  ARM64 library and displayed the expected neutral M1 picture through
  the document picker. Rotation and background return retained the picture.
  That run showed new Save, Reset and Load statuses only after
  backgrounding. See [M4-05](https://github.com/boburning/pinch64/issues/12)
  for the subsequent foreground checks.
- On an x86_64 emulator (Automated Test Device, API 37, 4 KB pages,
  SwiftShader, QEMU TCG), the library loaded and Open reported the missing
  picker. See [M1-04](https://github.com/boburning/pinch64/issues/24).
- A neutral image cannot verify controlled input, deterministic state
  continuation, audible playback, Vulkan, other execution backends, speed
  or full-game compatibility. A 16 KB library alignment check still needs
  separate runtime evidence on a 16 KB device. Physical qualification
  remains open under M4-05.
