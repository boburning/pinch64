# Pinch64 Android diagnostic app

The thin Android shell for the M1 direct-load diagnostic
([M1-04](https://github.com/boburning/pinch64/issues/24)). It loads a
diagnostic program, such as
[`cases/m1-input-video-audio/program.bin`](../cases/m1-input-video-audio/README.md),
runs one guest field per paced tick and draws each new scanout. This is an
early portability check, not the Android product UI.

## Ownership

| Owner | Owns |
| --- | --- |
| `pinch64-core` (through [`pinch64-android`](../crates/pinch64-android/README.md)) | The guest machine, guest time and state contents. |
| `DiagnosticViewModel` | The native session: one handle at a time, every native call on one serial dispatcher, release when cleared. It survives configuration changes. |
| `MainActivity` | The `SurfaceView` and its surface (drawing only between `surfaceCreated` and `surfaceDestroyed`), key and gamepad input, and the document picker. Fields run only while the activity is started (`repeatOnLifecycle(STARTED)`). |

Pacing follows the desktop adapter: one field per nominal field period; if the
schedule falls more than four fields behind, it restarts instead of running a
burst. Guest time never depends on host time.

- **Programs** are opened with the Storage Access Framework
  (`ACTION_OPEN_DOCUMENT`) and read through `ContentResolver`, so a document
  need not be a file. A read stops at 4 MiB (the base RDRAM size); the core
  still validates what fits.
- **State** is the shared envelope, the same bytes as a desktop state file. It
  is saved to `m1.state` in app-specific storage through the platform's
  `AtomicFile`. One file; a rejected state leaves the session unchanged.
- **Input.** Gamepads use Android's standard layout: A, B, L2 as Z, Start,
  D-pad, L1, R1, the left stick, and the right stick as C buttons. A keyboard
  uses the desktop's button keys (X, C, Z, Enter, T/F/G/H, A, S, I/K/J/L). Its
  arrow keys arrive as D-pad key codes, so here they press the D-pad.
- **Not provided:** audio output (each field's PCM is drained, not played),
  touch controls, settings, and recovery after process death.

## Building

Requirements:
- JDK 17 or later;
- the Rust toolchain from `rust-toolchain.toml` with the `aarch64-linux-android`
  and `x86_64-linux-android` targets;
- [cargo-ndk](https://github.com/bbqsrc/cargo-ndk) 4.1.2;
- an Android SDK with platform 37 and NDK `30.0.16248370`.

Installing the SDK components requires accepting the Android SDK License
Agreement. [DEPENDENCIES.md](../docs/DEPENDENCIES.md#toolchain-and-inputs-outside-cargo)
lists the exact inputs and download hosts.

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo install --locked cargo-ndk@4.1.2
cd android
echo "sdk.dir=$ANDROID_HOME" > local.properties
./gradlew assembleDebug
```

The `cargoNdk` task builds `libpinch64_android.so` for `arm64-v8a` and
`x86_64` with `cargo ndk -P 26 build --locked --release -p pinch64-android`,
and the APK packages them.

## Checks

- **Rust (no Android SDK needed).**
  - `cargo test -p pinch64-android` checks the adapter logic:
    - the README pictures as opaque ARGB;
    - buffer-size refusal;
    - restore continuation;
    - rejected states.
  - `pinch64-desktop`'s `tests/replay.rs` replays the recorded M1 sequence through the adapter's `Instance` and compares it field by field with the desktop and libretro adapters, fresh and after restoring each adapter's state.
- **JVM unit tests** (`./gradlew testDebugUnitTest`):
  - the controller mapping;
  - bounded document reads;
  - the lifecycle owner's rules, against a recording stand-in session.
- **The real JNI library on the host JVM.** Set the `pinch64.hostLibrary` property to a host build of the library:

  ```sh
  cargo build -p pinch64-android
  cd android
  ./gradlew testDebugUnitTest -Ppinch64.hostLibrary=$PWD/../target/debug/libpinch64_android.so
  ```

  `NativeLibraryTest` then runs the fixture through the native methods: it checks the README pictures, a restored state's continuation and rejections. Without the property those tests are reported as skipped. This exercises the JNI symbols, marshalling and handle release on Linux. It is not an Android run.

## What has not run

No Android execution has happened: no emulator (AVD) and no device.
- Loading, storage, surface, lifecycle and input on Android remain unverified.
- So does behaviour on 16 KB pages: the libraries' 16 KB `LOAD` alignment is a link property, not a run.
- [Android Studio/AVD execution](../docs/TESTING.md#optional-android-development-on-the-pc) is optional.
- Physical-device qualification belongs to [M4-05](https://github.com/boburning/pinch64/issues/12).
