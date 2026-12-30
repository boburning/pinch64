# Architecture and portability on December 11, 2026

[Assessment #564](https://github.com/boburning/pinch64/issues/564) examined
[`70a8e00`](https://github.com/boburning/pinch64/tree/70a8e00067b0880e6047469790e21c931bc2937a).
The [original findings and citations](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-11-architecture.md) cover the first Qt player
and then-optional compiled CPU backend. For their replacements see
[Slint](../DECISIONS.md#d13-frontend-delivery-boundaries) and the
[CPU campaign](../EXECUTION_STRATEGY.md#native-cpu-speed-measured-and-removed).
Use [Architecture](../ARCHITECTURE.md) for current contracts.

## Delivery and experiments

The [risk assessment](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-11-architecture.md#coverage-and-disposition-register) and
[original sequencing](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-11-architecture.md#delivery-and-experiments) prioritized truthful
restore outcomes and progress isolation. A late GPU write can corrupt
already restored memory. Retrying an observed MMIO write cannot undo
its first effect. A host-side cache is disposable only if rebuilding
reproduces all guest-visible effects. See the [design rationale](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-11-architecture.md#design-consequences),
[data classes](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-11-architecture.md#data-to-preserve) and [portability assumptions](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-11-architecture.md#portability-and-release).

The [earlier roadmap](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-09-roadmap.md#qualification-and-agent-workflow) and this
study both reproduced a no-progress retry. Check the [walker](../../crates/pinch64-conformance/src/walk/summary.rs),
[save alias cases](../../crates/pinch64-headless/tests/cartridge_run.rs),
[staged writer](../../crates/pinch64-host/src/storage.rs) and
[libretro tests](../../crates/pinch64-libretro/tests/cartridge.rs)
before interpreting the dated failures below. Current priorities come
from [live work selection](../WORK_SELECTION.md).

## Audit validation

- Debian 13 x86-64 and pinned Rust 1.100.1 built the locked headless
  target. Subsequent offline version and M0 runs passed, with 26/26 expected
  observations. The deliberate mismatch exited 1 and reported `gpr.r10`
  expected `0x38`, actual `0x37`. All 144 selected default-feature Rust tests
  across headless, host, Android and libretro passed. The Android tests
  exercised the Rust host adapter. All 13 selected core native CPU tests
  passed on x86-64 and exercised the compiled path. All six conformance
  parser tests passed. These tests exclude device and packaged Qt claims.
- The locked reference headless target linked for
  `aarch64-unknown-linux-musl`. `readelf` showed little-endian ELF64,
  machine AArch64. No guest executed on this cross-linked artifact.
  The locked normal/build dependency graph contained 31 package versions
  for headless, 69 with `native-cpu`, and 28 for Qt `player`. The headless
  graph keeps compiler, renderer and UI dependencies optional or separate.
- An isolated Linux headless CLI probe used the authored
  [SRAM-counter fixture][sram-fixture] and a synthetic save with first word 7.
  Input and output were distinct paths to the same inode. Running
  `pinch64 cartridge run --fields 2 --format json --save INPUT --save-out OUTPUT counter.z64`
  exited 0 with `save_written: true`, and rereading INPUT returned 8.
  A positive export to a distinct file and a same-path refusal remain
  covered by the existing tests. This establishes a real input-overwrite
  path for hard-linked destinations. A separate synthetic marker test of
  the shared writer reproduced overwrite through an already aliased staging
  file even with distinct intended input and output.
- An isolated Linux libretro callback harness loaded authored EDE and EDP
  cartridge fixtures. Both returned NTSC, 59.82610523004171 fps and
  serialize size zero. Setting all four frontend devices to None still
  caused an input-state callback query for port index 0 on the PAL fixture.
  This is direct ABI evidence. Real frontend timing, graphics negotiation and physical
  input remain separately qualified. [Libretro entry points][retro]
- A controlled walker mock produced three rounds with the same blocked
  name, with skip sets empty, one name, and the same one name. The shim
  stopped the probe. This identifies a no-progress path in the existing
  harness without asserting that the actual ROM currently repeats one.

## Evidence still needed

Applicable source traces and diagnostics identify failure and improvement
boundaries. They leave physical N64 calibration, wider retail coverage,
real RetroArch negotiation, sustained PC/audio/device measurements,
native ARM64/16 KiB Android gameplay, Apple translation and active executable
memory policies to their owning qualification work. No private cartridge,
save, firmware or owner PC was used by this audit. Reproduce future comparisons
with documented public inputs where feasible. Use existing compatibility
and affected-host evidence records for scoped private observations.

[sram-fixture]: https://github.com/boburning/pinch64/blob/70a8e00067b0880e6047469790e21c931bc2937a/crates/pinch64-headless/tests/cartridge_run.rs#L724-L815
[retro]: https://github.com/boburning/pinch64/blob/70a8e00067b0880e6047469790e21c931bc2937a/crates/pinch64-libretro/src/frontend.rs
