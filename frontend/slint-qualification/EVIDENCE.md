# Executed Slint qualification record

See [the December 14 Windows follow-up](WINDOWS.md) for the new baseline, ABI,
GPU observation and staged tests. The record below retains its original inputs.
The executable has since been retired; reproduce this record from the
[December 13 source](https://github.com/boburning/pinch64/tree/401eccd4dbf381abe71942bcd6537a5b1940610e/frontend/slint-qualification)
and its pinned instructions, not current main.

Recorded 2026-12-13 (America/New_York). **The bounded integration passes with
Slint's headless software renderer and actual paraLLEl-RDP output. A native
window and a GPU-accelerated Slint renderer remain unqualified.** This is a
research prototype, not a complete replacement for the Qt player. The
[frontend reassessment](../../docs/audits/2026-12-13-frontend-reassessment.md)
owns the comparative decision.

## Source and environment

The production baseline is `4db407e1ff2c94b262cd42e745048ab9657e50ae`; the
paraLLEl-RDP submodule is `388d70f5835b352d841d9d9e5a08c5de01470f41`.
Existing production source and root manifests were unchanged by this probe.
Its separate manifest and lockfile pin Slint, Slint's build helper and its free
testing backend to **1.19.1**. Shared production package versions were aligned
with the root lockfile; Slint can still unify additional transitive features.
Optional `native-gpu` dependencies were resolved but that feature was not built.

| Item | Executed configuration |
| --- | --- |
| Host | Debian 13, Linux 6.18.64, x86_64, glibc 2.41 |
| Rust / Cargo | 1.100.1, as pinned by the repository |
| C++ / CMake | GCC 14.2.0 / CMake 4.5.1 |
| UI | Slint 1.19.1 testing backend, real software rasterizer, system time, threaded event queue |
| Guest renderer | Production paraLLEl-RDP using Mesa lavapipe; reported device `llvmpipe (LLVM 19.1.7, 256 bits)`, CPU device type 4, Vulkan 1.4.305 |
| Audio / SDL video | `SDL_AUDIO_DRIVER=dummy SDL_VIDEO_DRIVER=dummy`; production audio batches observed |
| Guest workload | Existing authored Qt workflow fixture, 4 MiB memory, fresh isolated profiles |

The Rust toolchain, CMake and native build prerequisites were provisioned in a
disposable scratch prefix. There was no Qt SDK dependency for this binary.
This retains a temporary C++ shim over the authoritative
[`bridge.h`](https://github.com/boburning/pinch64/blob/401eccd4dbf381abe71942bcd6537a5b1940610e/frontend/qt/bridge.h), plus a small reduced C ABI shared with Rust.
Opaque player handles, strings and key bindings also use the existing ABI.
The shim is experiment-only; a safe public Rust session API has not been
extracted. The production worker owns session lifetime, renderer, save policy,
input settings, SDL audio and pacing.

The callback copies the borrowed RGBA frame into one Slint `SharedPixelBuffer`
before the production poll returns, then moves that buffer into the image.
Worker notifications coalesce into the Slint event queue; an 8 ms service timer
also services production SDL input/audio. This proves compatibility with that
CPU frame route, not a lower-copy or lower-wake implementation than Qt.

## Actual outcomes

Each JSON entry is an observation in one bounded workflow, not a separate test
case. Semantic actions use Slint's free accessible-label/default-action API;
gameplay uses the window key event path. Later observations require completed
worker phases. Entries named `semantic_open`, `semantic_resume` and
`semantic_end_session` record requests and may still show the preceding phase.

| Execution | Result and evidence |
| --- | --- |
| Fresh session | [Passed](evidence/first.json): actual red frame; routed Return presses/releases Start bit 17 and literal `<` leaves keys clear; A key makes the image green; window-inactive event releases held A and returns it to red; Pause reaches paused state and fields remain stable; overlay is inspectable; Resume advances fields; B advances SRAM; End reaches Home with saved counter 1. |
| Second process, same profile | [Passed](evidence/reopen.json): ordinary saved progress loads; boot advances counter 1 to 2 and B advances it to 3; End leaves counter 3. |
| Deliberate save conflict | [Passed](evidence/conflict.json): after live counter 1, external bytes are replaced with counter 66 while paused. End and a subsequent routed window-close request are refused with problem 6 and save-blocked state; the paused window remains visible. **Copy saves and end** preserves the external bytes and produces the complete live save plus `complete.sha256`, then returns Home. |
| Immediate close after accepted Open | [Passed](evidence/close-opening.json): the window remains visible when CloseRequested arrives before the first current poll, despite its cached Home view. Production cancellation settles at Home with no pending work before the window hides. |
| Stripped staged binary | [Passed](evidence/staged.json): same fresh journey and final counter 1 from a copied executable outside the build output, with development paths removed from its launch environment. |
| Native Winit/software launch | [Unavailable](evidence/native-unavailable.json), exit 1: no display variables; Xvfb also cannot establish a socket in this host. An ordinary AF_UNIX socket creation probe returned EPERM. No native result is counted as a pass. |
| Formatting and focused lint | `cargo fmt --check` and release `cargo clippy --locked --no-deps -- -D warnings` passed for the isolated workspace. |
| Separate dependency policy | [Not passed](DEPENDENCIES.md): source policy passes, advisory and license gates fail. Root `Required` excludes the separate lockfile. No dependency or policy change was made to suppress these results. |

The final [playing](evidence/playing.png), [paused](evidence/paused.png), and
[save-conflict](evidence/save-conflict.png) captures were opened and visually
inspected. They show the real rendered image in a 4:3 aperture and the composed
pause/recovery overlay. They are software snapshots, not screen captures or
evidence of a native compositor. The colours and widgets are a minimal probe;
this is not an approved product visual design.

### Independent persistence oracle and a corrected false failure

The oracle comes from the existing source, separately from the journey's
observations: [`cartridge_profile`](https://github.com/boburning/pinch64/blob/401eccd4dbf381abe71942bcd6537a5b1940610e/crates/pinch64-core/src/diagnostic.rs)
fills missing SRAM with `0xff`, and
[`count_sram`](https://github.com/boburning/pinch64/blob/401eccd4dbf381abe71942bcd6537a5b1940610e/crates/pinch64-desktop/tests/support/mod.rs) uses MIPS
`ADDIU` on the first big-endian word. Thus a fresh `0xffffffff` wraps to 0 on
boot, becomes 1 on B, and a second process advances 1 to 2 on boot and then to
3 on B. Every remaining byte stays `0xff` in this fixture.

The final output files were compared against independently constructed complete
32,768-byte buffers. [save-oracle.json](evidence/save-oracle.json) records all
five full-file comparisons and hashes: first 1, reopen 3, conflicting external
66, recovered live 1, and staged 1. Recovery also requires the production
completion receipt. The fixture SHA-256 is
`454575a400b772f6a35aad657d5dfe4fd88903879f0641c1bd5f6bbb59cf019f`.

An earlier harness incorrectly assumed zero-filled fresh SRAM and conflated a
missing file with counter 0. Its
[failed output is retained](evidence/superseded-wrong-oracle.json). That was a
false oracle, not an established guest or input defect. The corrected journey
distinguishes absent saves from zero, uses wrapping increments, and waits for
the actual save publication before advancing. The passing records above were
regenerated after the correction and final source/lint changes; preliminary
results are not used as acceptance evidence.

### Independent review regressions

Independent review of `c47642d` found real adapter defects: Slint encodes Return
as LF while the production portable map expects CR, the ASCII fallback allowed
literal punctuation to alias arrow encodings, and window close trusted a cached
Home phase immediately after an accepted Open. New routed checks were run
against that behaviour before repair. The
[retained failed observations](evidence/review-regressions-before-fix.json)
show Return mask 0 instead of 131072, literal `<` setting arrow mask 1, and the
window hiding before any current production observation.

The corrected translator was checked against the supported set in
[`keyboard.rs`](https://github.com/boburning/pinch64/blob/401eccd4dbf381abe71942bcd6537a5b1940610e/crates/pinch64-sdl/src/keyboard.rs): letters, digits,
Space, arrows and Enter. Return now maps to CR; ordinary punctuation is rejected.
The close handler records intent and waits for a fresh production poll. It uses
the existing cancellation for Opening/Choosing, waits through pending work,
and requests one save-aware Return. It hides only at observed Home/None; a
completed refusal clears the close intent and retains the live session. Hiding
runs after releasing the engine borrow so focus callbacks can run safely.
All final successful records were regenerated after these repairs. The Return
check qualifies the routed portable key mask, not a physical keyboard or an
authored fixture response to Start.

## Reproduction of the recorded commands

The [historical README](https://github.com/boburning/pinch64/blob/401eccd4dbf381abe71942bcd6537a5b1940610e/frontend/slint-qualification/README.md) supplies ordinary prerequisite and native-trial
instructions. These are the commands and exact scratch paths for this run,
from the repository root. The environment file supplies the local toolchain,
native development prefix and `VK_DRIVER_FILES` for lavapipe; it is host setup,
not a repository dependency.

```sh
. /workspace/scratch/c8f6c90a0c06/qualification-env.sh
cargo fmt --check --manifest-path frontend/slint-qualification/Cargo.toml
cargo clippy --locked --release --manifest-path frontend/slint-qualification/Cargo.toml --no-deps -- -D warnings
cargo build --locked --release --manifest-path frontend/slint-qualification/Cargo.toml
rustc --edition=2024 frontend/qt/tests/make-fixture.rs -o /workspace/scratch/c8f6c90a0c06/make-slint-fixture
/workspace/scratch/c8f6c90a0c06/make-slint-fixture /workspace/scratch/c8f6c90a0c06/slint-fill-input.z64 /workspace/scratch/c8f6c90a0c06/slint-alternate.z64

SDL_AUDIO_DRIVER=dummy SDL_VIDEO_DRIVER=dummy frontend/slint-qualification/target/release/pinch64-slint-qualification --headless --cartridge /workspace/scratch/c8f6c90a0c06/slint-fill-input.z64 --profile /workspace/scratch/c8f6c90a0c06/slint-repair-close-opening-profile --report /workspace/scratch/c8f6c90a0c06/slint-repair-close-opening.json --exercise-close-opening
SDL_AUDIO_DRIVER=dummy SDL_VIDEO_DRIVER=dummy frontend/slint-qualification/target/release/pinch64-slint-qualification --headless --cartridge /workspace/scratch/c8f6c90a0c06/slint-fill-input.z64 --profile /workspace/scratch/c8f6c90a0c06/slint-repair-profile --report /workspace/scratch/c8f6c90a0c06/slint-repair-first.json --captures /workspace/scratch/c8f6c90a0c06/slint-repair-captures
SDL_AUDIO_DRIVER=dummy SDL_VIDEO_DRIVER=dummy frontend/slint-qualification/target/release/pinch64-slint-qualification --headless --cartridge /workspace/scratch/c8f6c90a0c06/slint-fill-input.z64 --profile /workspace/scratch/c8f6c90a0c06/slint-repair-profile --report /workspace/scratch/c8f6c90a0c06/slint-repair-reopen.json
SDL_AUDIO_DRIVER=dummy SDL_VIDEO_DRIVER=dummy frontend/slint-qualification/target/release/pinch64-slint-qualification --headless --cartridge /workspace/scratch/c8f6c90a0c06/slint-fill-input.z64 --profile /workspace/scratch/c8f6c90a0c06/slint-repair-conflict-profile --report /workspace/scratch/c8f6c90a0c06/slint-repair-conflict.json --captures /workspace/scratch/c8f6c90a0c06/slint-repair-conflict-captures --exercise-conflict

SLINT_BACKEND=winit-software SDL_AUDIO_DRIVER=dummy SDL_VIDEO_DRIVER=dummy frontend/slint-qualification/target/release/pinch64-slint-qualification --cartridge /workspace/scratch/c8f6c90a0c06/slint-fill-input.z64 --profile /workspace/scratch/c8f6c90a0c06/slint-repair-native-profile
```

The last command is expected to remain unavailable on this host. A repeat of
the fresh runs must use new profile directories, or their counter expectations
will be different. There is a 120-second journey deadline; an unmet condition
produces a failed report and nonzero exit.

The staged run copied the final release binary to
`frontend/slint-qualification/target/stage/bin/`, used `strip --strip-debug`,
and launched from `target/stage` with only `HOME`, locale and temporary-directory
variables inherited. Its explicit environment was `PATH=/usr/bin:/bin`,
`SDL_AUDIO_DRIVER=dummy`, `SDL_VIDEO_DRIVER=dummy`, and the same
`VK_DRIVER_FILES` lavapipe ICD. It used `--headless`, the same cartridge,
profile `/workspace/scratch/c8f6c90a0c06/slint-repair-staged-profile`
and report `/workspace/scratch/c8f6c90a0c06/slint-repair-staged.json`.
The dynamic dependencies resolved from base system libraries, including
libstdc++, glibc, fontconfig, freetype and their dependencies, with no Qt or
toolchain library dependency. The local Vulkan loader/driver remains a runtime
prerequisite. This was not a clean-machine or native distribution test.

The final release executable is 226,455,784 bytes with debug information; the
staged copy is 31,227,264 bytes. These are prototype artifact facts, not a
feature-equivalent package-size comparison with Qt. Build duration, cold-start
latency, CPU/GPU use, memory, wake efficiency and presentation timing are not
qualified by these short functional runs. Numeric event timestamps and worker
statistics in the JSON are diagnostics, not a performance result.

## Hashes and remaining limits

[manifest.json](evidence/manifest.json) gives SHA-256 for the exact source,
lockfile, fixture, final binaries and compact evidence. Neither generated
profiles nor binaries are included in the repository.

The run does not qualify Windows, hardware GPU rendering, native fullscreen or
focus behavior, physical controllers/hotplug, controller menu navigation, native
file dialogs, screen readers, audio endpoint behaviour or display latency.
Resize and fullscreen were requested through the UI; their native result was
not observed. Settings loading is reused but the full settings UI is absent.
The finite next Winit/FemtoVG-WGPU trial and its fallback caveat are documented
in the README. A requested graphics backend is insufficient evidence: the
actual API and adapter must be observed. The complete accepted workflow cohort,
native packaging and a safe service API still stand between this probe and
production cutover and retirement of Qt.
