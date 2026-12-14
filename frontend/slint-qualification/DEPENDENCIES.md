# Isolated Slint experiment: dependency review

This is a read-only review of `frontend/slint-qualification/Cargo.toml` and its separate lockfile against the accepted `docs/DEPENDENCIES.md` and `deny.toml`. No manifests, source files, lockfiles, root policy, or remote records were changed. It is not a release-license or package-redistribution acceptance.

## Outcome

**Source policy passes. Advisory and license policy do not pass.** Root `Required` does not assess this separate lockfile and must not be represented as qualification of these dependencies. The failures need to remain explicit in the experiment's status and architecture assessment.

The advisory failures are upstream integration work, not a compatible lockfile refresh. License errors report missing root allowances, not demonstrated legal incompatibility. Do not suppress the notices or broaden the global allow-list to make the experiment green. Any accepted policy disposition must be reviewed through the existing process and scoped to the actual adoption.

## Reproducible checks and input identity

The manifest and lock have since been retired. The checks below describe the
[December 13 checkout](https://github.com/boburning/pinch64/tree/401eccd4dbf381abe71942bcd6537a5b1940610e);
the [Windows refresh](#windows-trial-refresh-december-14) records its later
inputs. Use the [archive index](README.md) to select the matching historical
checkout. The findings and input hashes below remain as recorded.

Used **cargo-deny 0.22.3**, downloading exactly the release archive named by `.github/workflows/ci.yml` and verifying its pinned SHA-256 `f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c` before execution. RustSec database revision was `9af89d8dc6de67777f9d58b78106c8add835ea2b`.

Commands from the repository root, with the tool on PATH:

```sh
cargo-deny --manifest-path frontend/slint-qualification/Cargo.toml \
  --config deny.toml --locked -f json check advisories sources
cargo-deny --manifest-path frontend/slint-qualification/Cargo.toml \
  --config deny.toml --locked -f json check licenses
cargo-deny --manifest-path frontend/slint-qualification/Cargo.toml \
  --config deny.toml --locked --target x86_64-unknown-linux-gnu \
  -f json check advisories sources
```

Exit codes were **1** for all-target advisories/sources, **4** for licenses, and **1** for Linux-target advisories/sources. Source-check summaries contained zero errors; the nonzero combined status came from advisories. Candidate source is `c47642d`; the input hashes below identify the dependency files independently.

The unchanged root configuration enables all declared package features and all targets. This therefore includes the experiment's optional `native-gpu` feature, not only the software configuration exercised by the headless test. Linux-target confirmation reproduces every advisory failure; they are not merely unsupported-target lock entries. Cargo trees were also read for Linux and Windows normal/build edges. No Windows execution occurred.

| Input | SHA-256 |
| --- | --- |
| `deny.toml` | `8096719b50fd59b1705f651f949df4fc4069d751b32596caff0773de89fc0ae0` |
| Experiment manifest | `ff8951796a42041f47b12cecc7cba03cc300cd85b0b97d4287ed3944c24a56ac` |
| Experiment lockfile | `49e732b400f7e37c04df78d0c1f904f5d6b5f9d4624a1dd0c650d1ccffb1d6bc` |

The [structured result](evidence/dependency-policy.json) preserves input hashes,
check summaries and exact rejected license expressions. The
[upstream version observations](evidence/upstream-versions.json) preserve the
primary crate metadata used to assess compatible updates. Graph membership does
not establish which code a linker retained in an executable.

## Advisory findings and repair boundaries

All five findings are **informational unmaintained advisories**, treated as errors by Pinch64's accepted `unmaintained = "all"` policy. This output reported no separate vulnerability, unsoundness or yanked-package finding. That is the result for the checked database and graph, not a general security guarantee.

| Notice | Active dependency path and current constraint | Repair boundary |
| --- | --- | --- |
| [RUSTSEC-2026-0370](https://rustsec.org/advisories/RUSTSEC-2026-0370), `zvariant` 5.15.1 | Slint winit -> zbus ^5.14; additionally AccessKit Unix -> zbus ^5.19 and AccessKit AT-SPI common -> zvariant ^5.15. AT-SPI brings further direct uses. | The advisory moves the wire API to zbus 6. There is no patched zvariant version. Requires coordinating Slint's own Linux integration and accessibility stack/API consumers. |
| [RUSTSEC-2026-0371](https://rustsec.org/advisories/RUSTSEC-2026-0371), `zbus_names` 4.3.5 | zbus 5.19 -> zbus_names ^4.3.4; AT-SPI common also requires ^4.1.1. | The replacement lives in zbus 6's names module; no patched version satisfies existing use unchanged. |
| [RUSTSEC-2026-0372](https://rustsec.org/advisories/RUSTSEC-2026-0372), `zvariant_derive` 5.15.1 | zvariant 5.15.1 -> its derive crate. | Derives move into zbus 6. Same coordinated migration, not an independent patch bump. |
| [RUSTSEC-2026-0441](https://rustsec.org/advisories/RUSTSEC-2026-0441), `pin-utils` 0.1.1 | Slint build and Slint macros -> spin_on ^0.1 -> pin-utils ^0.1.0. Active at build/proc-macro time on PC. | RustSec recommends standard `core::pin::pin!` for local pinning; spin_on/consumers must change source. No patched pin-utils version or newer spin_on release was available. |
| [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543), `chrono` 0.4.46 | i-slint-core 1.19.1 unconditionally depends on chrono ^0.4, with alloc and without default features; actual platform/std features can add further functionality. | Advisory covers all chrono versions and recommends jiff/time. Requires adapting Slint's implementation, not changing Pinch64's own time helper. |

Current [crates.io Slint metadata](https://crates.io/api/v1/crates/slint), [spin_on metadata](https://crates.io/api/v1/crates/spin_on), [AccessKit Unix metadata](https://crates.io/api/v1/crates/accesskit_unix), and [AccessKit AT-SPI metadata](https://crates.io/api/v1/crates/accesskit_atspi_common) confirm that the locked versions (1.19.1, 0.1.1, 0.24.2, 0.21.2 respectively) are their latest stable releases at this check. [zbus metadata](https://crates.io/api/v1/crates/zbus) lists 6.6.0 as latest, outside consumers' ^5 requirements. [chrono](https://crates.io/api/v1/crates/chrono) and [pin-utils](https://crates.io/api/v1/crates/pin-utils) likewise resolve to their latest versions. Raw API observations are preserved in [upstream-versions.json](evidence/upstream-versions.json).

Disabling accessibility is not an adequate repair: the Slint winit backend itself uses zbus on Linux, and it would remove a required product capability. Compiler/time dependencies remain independently. A local patch or supported upstream update could address these findings, but neither was implemented or qualified here. A floating Git dependency or an unreviewed fork would add source-policy obligations.

## License findings

The check fails because the following expressions have no allowed branch in current root policy. Their occurrence is not proof that they cannot be distributed with Pinch64.

| Dependency | Declared expression requiring disposition | Scope and concrete obligation |
| --- | --- | --- |
| Slint 1.19.1 family, compiler/build/macros and internal backends | `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0` | Root currently allows `GPL-3.0-or-later`, not `GPL-3.0-only`. The published GPLv3 option is the natural option to evaluate for a GPLv3 Pinch64 distribution. Preserve the selected exact terms and corresponding source; do not imply all Slint code is GPL-or-later. No commercial or royalty-free alternative has been accepted by this review. |
| arrayref 0.3.9 | `BSD-2-Clause` | Preserve copyright, conditions and disclaimer in redistributed source and applicable binary materials. |
| tiny-skia / tiny-skia-path 0.12.0 | `BSD-3-Clause` | Same preservation, plus the non-endorsement clause. These Rust crates occur in the actual PC graph. |
| libloading 0.8.9 | `ISC` | Preserve copyright and permission notice in copies. |
| clipboard-win 5.5.0; error-code 3.4.0 | `BSL-1.0` | Windows graph; preserve applicable license/copyright text for source/derivative distributions. clipboard-win's downloaded crate lacks a top-level license text, so a package notice collector must resolve the pinned upstream notice rather than silently omit it. |
| bindgen 0.73.2 | `BSD-3-Clause` | Reached through Skia by an Apple non-macOS target edge in the all-target check. Not reached by this Linux, Windows or macOS PC feature configuration. |

Read the actual BSD, ISC, BSL and Slint license files in the fetched crate archives. The standard permissive terms above are notice-preservation work; the policy diagnostic itself only says that they are absent from the allow-list. This is not completed distribution legal review. Native library and asset notices require a separate package inventory under M5-05.

Published Slint crate source provenance identifies commit [`5d235f5fbf237c74d18c1c6af4dd1821fe46acd0`](https://github.com/slint-ui/slint/tree/5d235f5fbf237c74d18c1c6af4dd1821fe46acd0). AccessKit crates identify [`6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8`](https://github.com/AccessKit/accesskit/tree/6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8). Cargo's committed lockfile records registry checksums; the checked source closure uses crates.io plus local Pinch64 paths, with no adopted Git/alternative registry source.

## Native inputs and feature boundaries

The experiment deliberately selects winit's X11 backend, the Slint software renderer, accessibility, and an opt-in femtovg-wgpu renderer. It adds a small C++ adapter compiled by `cc` and reuses Pinch64's production SDL/paraLLEl-RDP services. It does not remove that existing C/C++ compiler and Vulkan/SDL input chain.

Slint's PC software route adds system-font discovery. `yeslogic-fontconfig-sys` probes fontconfig with pkg-config unless its supported dlopen selection is used. The observed staged Linux binary links fontconfig and its system dependencies (including FreeType/Expat/compression libraries). Window/input/GPU libraries loaded dynamically are not exhaustively described by `ldd`; X11, keyboard, accessibility/D-Bus and optional GPU backend behavior remain platform prerequisites. A clean-machine package must inventory these runtime choices and fonts.

Do not count all locked backends as actual PC build inputs: the all-target graph includes Skia through winit's Apple non-macOS edge, but target-specific Cargo trees show **no Skia or bindgen path for Linux, Windows or macOS** with these declared features. The optional femtovg-wgpu route adds wgpu's target-specific graphics stack; its compilation and actual GPU behavior remain separate qualifications. The experiment does not enable an Android Slint backend, so it makes no Android build/packaging claim.

## Readiness implication

The isolated working experiment can inform the architecture assessment, with these limitations attached. It is not an accepted production dependency adoption. A root CI pass cannot close the separate graph's gates. Before production promotion, resolve or explicitly review the upstream maintenance dispositions, choose and record exact license terms/notices, add coverage for the owning lockfile, and qualify the intended platform package. Keeping the failed policy evidence visible is preferable to treating workspace isolation as a passing check.

## Windows trial refresh, December 14

The preceding review and hashes describe the December 13 inputs. At
`32ef95eb44335745fbf3cebb93f5bb4b3d921ca0` the manifest SHA-256 is
`de409dc3f4626441c6fedaaa088b9b35b61e39859b038d7454783ed51a2eaaa9`
and lock SHA-256 is
`a0092ec2fc15de19c2ba536c1bdb6633377c95020989a7c62b1e7997a1cc64db`.
Same verified CI cargo-deny 0.22.3 and root config, RustSec
`65a1036c9f9dd0462391d097dc7c0933d33e7e65`. Use the command above with
`check advisories sources licenses` and each target below. All exited 5.

| Target | Unmaintained errors | Source errors | License rejections |
| --- | ---: | ---: | ---: |
| All | 5 | 0 | 20 |
| x86_64-pc-windows-msvc | 2 | 0 | 18 |
| x86_64-unknown-linux-gnu | 5 | 0 | 16 |

Same notices and license families as above. Windows has 0441 (build) and
0543 (runtime), Linux also has the three D-Bus notices. Kept accessibility.
Aligned cc, find-msvc-tools, autocfg, indexmap, cpufeatures and hybrid-array
with main. A subsequent Cargo update dry run offered pxfm and swash changes
with new font dependencies, no repair for these findings. No exception
proposed for a research-only graph. Retain the distribution and upstream
work above as prerequisites if adoption is reconsidered.

The probe now calls the already locked getrandom 0.4.4 directly for the new
card serial argument. Failure refuses Open. The native feature enables
[Slint's versioned graphics callback](https://docs.slint.dev/latest/docs/rust/slint/enum.GraphicsAPI)
for observation. Its weak Android feature reference adds android-build and
the activity backend to the lock, neither to the Windows build. No shared
device or new native image path was introduced.
