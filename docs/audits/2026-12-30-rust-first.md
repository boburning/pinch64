# Development tools and Rust ownership

The [development guide](../DEVELOPMENT.md#bootstrap-and-build-inputs) owns
current commands. This is the evidence behind
[#2467](https://github.com/boburning/pinch64/issues/2467). The input checkout
was `8e12a113`. We inspected the fetched `b9ee4dff` and incorporated the
per-processor native work at `b2228052`. The [decisions](../DECISIONS.md#register)
and [roadmap](../PRODUCT_ROADMAP.md) keep useful native execution and
program understanding ahead of tooling work. No changes to default execution,
release authority, runner capacity or device qualification follow from the
language of a tool.

## Provisioning decision

Keep rustup, Cargo, the Gradle wrapper and host packages. Put only the few
additional binaries used by these jobs in [one input](../../tools/ci/aux-tools.toml).
The [Cargo alias](../../.cargo/config.toml) dispatches to non-default packages
with `--locked`. It needs no new global command or shell activation. A build
of the reference diagnostic needs none of the task packages. See
[Cargo aliases](https://doc.rust-lang.org/cargo/reference/config.html#alias)
and [cargo-xtask](https://github.com/matklad/cargo-xtask).

### Trial, December 30

Observed in one Debian 13 x86-64 cloud environment, four CPUs shared with
ongoing builds. Wall times describe these runs only. Rustup 1.29.3 already
had Rust 1.101.0 and 1.100.1. Registry sources were warm. We used isolated
mise data, cache and configuration, and copied rustup state for the Rust
trial. The Linux x64 release of mise 2026.12.21 was 80,880,362 bytes,
2.17 s by curl, 236 MiB unpacked. We verified the GitHub release digest.

We trusted a scratch `mise.toml` with `actionlint = "1.7.12"` and
`cargo-deny = "0.22.3"` under `[tools]`. Both resolved to Aqua. We ran
`mise lock --platform linux-x64 --platform windows-x64`, then
`mise install --locked` twice. The other variant also opted Rust into
`idiomatic_version_file_enable_tools` under `[settings]` with an unchanged
copy of `rust-toolchain.toml`. No second Rust version was declared.

| Observed operation | Two binaries only | Also reading the Rust file |
| --- | ---: | ---: |
| Generate both platform entries, including provenance downloads | 1.52 s | 2.05 s |
| First locked Linux install | 0.77 s | 1.92 s |
| Repeat locked install | 0.044 s | 0.068 s |
| Additional local data / cache | 15 / 4.8 MiB | 15 / 4.8 MiB |

- Both versions of mise configuration and direct download selected the same
  Linux binaries byte for byte. Direct curl transfers were 2,353,908 and
  5,046,992 bytes (0.38 and 0.56 s) before extraction. The conventional
  workflow already requires ShellCheck. Mise warned that its registry
  deprecates the actionlint entry. That warning concerns the registry.
- Rustup read 1.101.0 from the file. `RUSTUP_TOOLCHAIN=1.100.1 cargo -V`
  selected 1.100.1 directly and through the two-binary variant. Adding
  mise Rust support selected 1.101.0 in the same environment and updated
  the **copied** rustup to 1.29.4. `cargo +1.100.1 -V` still selected
  1.100.1. The prerequisite check rejected the mismatched toolchain.
  See [Rust selection in mise](https://mise.jdx.dev/lang/rust.html) and
  [rustup precedence](https://rust-lang.github.io/rustup/overrides.html).
- Median process startup over 15 warm version probes, direct / `mise exec`
  with Rust enabled, was 4.15 / 62.86 ms for actionlint, 0.96 / 57.29 ms
  for cargo-deny and 38.3 / 69.0 ms for Cargo. Shell activation or one
  `exec` per job changes this cost. We ran the same workflow lint with
  ShellCheck, local patch audit and bans/licenses/sources on the workspace
  twice. Direct runs took 4.84 and 4.80 s. One thin `mise exec` per run took
  4.54 and 4.67 s. All passed. These samples do not establish a speedup.
- The first `cargo xtask setup ci` with an empty target directory, two
  build jobs, no debug symbols and cached crates cost 47.51 s including
  downloads. Reinstallation cost 2.78 s and an offline `doctor ci` took
  1.66 s under load. That build directory was 88 MiB. In a second fresh
  directory the initial CI, package, fixture, repository and dispatcher
  tests (`cargo test --locked --profile dev`) took 89.75 s. With those
  dependencies built, setup took 5.00 s and doctor 1.14 s. These are
  pre-integration measurements of the tool set at `8f86b082` plus the
  setup implementation. They exclude hosted queue time. Local users can
  reuse the installed binaries directly. No installer runs per commit,
  hook event or ordinary build.

### Alternatives and limits

| Option | What it controls and what another owner still supplies |
| --- | --- |
| [Mise](https://mise.jdx.dev/dev-tools/backends/) | The strongest alternative here is the two-binary variant. It saves installer code, handles [native Windows](https://mise.jdx.dev/installing-mise.html#windows), and locks download metadata for several platforms. It adds a bootstrap binary, config trust, [platform lock refresh](https://mise.jdx.dev/dev-tools/mise-lock.html) and registry decisions. On [CI](https://mise.jdx.dev/continuous-integration.html) it would also require pinning the installer and restricting cache saves. Restored install trees are trusted. A locked download cache is different. |
| [Aqua](https://aquaproj.github.io/docs/) | Declarative binary registry with its own pin and checksums. [Windows support](https://aquaproj.github.io/docs/reference/windows-support/) depends on the individual tool. Useful across many release assets. These two Linux releases already have checked digests and a Renovate rule for actionlint. |
| [Proto](https://titon.dev/proto/docs) | Supports Windows and Linux. Its [tool list](https://titon.dev/proto/docs/tool) delegates Rust to rustup and marks Java unstable. [Opt-in locks](https://titon.dev/proto/docs/advanced/lockfile) exclude native installers such as rustup. Another plugin and shim environment buys little for these jobs. |
| [asdf](https://asdf-vm.com/guide/getting-started.html) | Version selection via plugins, suitable in Linux or WSL2. It lacks native Windows support. [WSL](https://learn.microsoft.com/en-us/windows/wsl/setup/environment) has a separate Linux toolchain and filesystem. |
| [Nix](https://nix.dev/install-nix.html), [development containers](https://containers.dev/overview) | Can capture more Linux userspace including libraries and OS packages. Nix on Windows uses WSL2. A container needs an engine, client and maintained image. Neither environment exercises Windows MSVC, Win32 synchronization, actual USB grants or the owner's GPU. |
| [Just](https://just.systems/man/en/), [Task](https://taskfile.dev/docs/guide), [cargo-make](https://sagiegurari.github.io/cargo-make/) | Cross-platform command shortcuts and task dependencies. All add another command definition and installation. Cargo already selects packages and profiles. Actions owns job dependencies, concurrency and permissions. |

The two-binary trial leaves Rust alone and has a clear cold installation
advantage on this host. Here those tools serve the same Linux jobs, one
pinned release asset already has bot updates, and the Rust checks also run
as part of the repository tests. Retain the existing download hosts and one
review path for updates. Reconsider a locked manager if several platforms
need a growing shared binary set or if setup becomes a measured bottleneck.
The language used to implement a third-party tool played no role.

Mise's registry offered core Rust and Java, Android SDK via vfox and Android
CLI via HTTP, with no `cargo-ndk` short name in the tested registry.
The [Gradle wrapper](https://docs.gradle.org/current/userguide/gradle_wrapper.html)
still owns Gradle and its distribution digest. Gradle owns the pinned
[SDK and side-by-side NDK](https://developer.android.com/studio/projects/install-ndk).
Rustup owns Android targets and [cargo-ndk](https://github.com/bbqsrc/cargo-ndk)
links the libraries. Neither tool version pins nor a container establishes
matching host libraries, drivers, hardware or timings. Windows lock resolution
was metadata only. We did not time native Windows, WSL, a fresh Rust install,
a clean Android host or [GitHub runner](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)
startup. No runner, service or cache was added.
