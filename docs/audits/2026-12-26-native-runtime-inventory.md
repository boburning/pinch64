# Headless runtime integration study, December 26, 2026

[#2127 accepted the public trial](https://github.com/boburning/pinch64/issues/2127#issuecomment-8202417335).
Both drafts closed as superseded. The [original landing plan](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-native-runtime-inventory.md#order-and-evidence)
and [file inventory](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-native-runtime-inventory.md#path-inventory) describe the drafts.
Use [the Rust workflow](../../tools/bench/README.md#run-the-public-native-trial)
for current commands and [D33](../DECISIONS.md#d33-delivery-boundaries)
for research scope. This work did not demonstrate a private game,
a speedup or production adoption.

## What was compared

The comparison covered 95 distinct paths. It used the merge bases of the drafts with
[`e5fd9381`](https://github.com/boburning/pinch64/commit/e5fd93812a645f3548783ea5994fdddc93221e07).
A tip-to-tip diff also included intervening changes on `main`.
See the [reproduction and conflicts](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-native-runtime-inventory.md#what-was-compared).

| Source | Tip | Base | Changed paths |
| --- | --- | --- | ---: |
| A · [#1838](https://github.com/boburning/pinch64/pull/1838) | [`b9d06ec7`](https://github.com/boburning/pinch64/commit/b9d06ec7d8b8f1dee7cfacf7cf14e90e3b29ed2c) | [`96d319f2`](https://github.com/boburning/pinch64/commit/96d319f29950d9cf1ebc10a7568642aca6227742) with main | 72 |
| [#2040](https://github.com/boburning/pinch64/pull/2040) including its base runtime | [`35781b48`](https://github.com/boburning/pinch64/commit/35781b487da861ce306771c62aa0811cd43d353a) | [`16e3344e`](https://github.com/boburning/pinch64/commit/16e3344ebddb2ea665b27ac4be04567846db4b4c) with main | 93 |
| B · additions and edits on top of the older #1838 | [`35781b48`](https://github.com/boburning/pinch64/commit/35781b487da861ce306771c62aa0811cd43d353a) | [`9bbcf5a3`](https://github.com/boburning/pinch64/commit/9bbcf5a360ec8f3f8008dfa6fe2e29a675d91d40) shared with A | 42 |

### Why isolation comes first for Rust

Both [core](https://github.com/boburning/pinch64/blob/e5fd93812a645f3548783ea5994fdddc93221e07/crates/pinch64-core/build.rs#L34-L75) and
[host](https://github.com/boburning/pinch64/blob/e5fd93812a645f3548783ea5994fdddc93221e07/crates/pinch64-host/build.rs#L24-L60) hash source files.
An unused, comment-only Rust file in either source tree changed the ordinary
headless executable in the [four-build control](https://github.com/boburning/pinch64/issues/2127#issuecomment-8106562156).
The snapshot layout stayed constant. Removing both markers restored the
original bytes. [A's layout filter](https://github.com/boburning/pinch64/blob/b9d06ec7d8b8f1dee7cfacf7cf14e90e3b29ed2c/crates/pinch64-core/build.rs#L46-L58) runs after
the core hash. Keep research sources outside the ordinary fingerprints and
verify what Cargo actually builds. A disabled feature alone is insufficient.

## Public trial acceptance

The [draft trial](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/tools/native_trial.py#L194-L225)
compared two coarse-timing runs. An [early public attempt](https://github.com/boburning/pinch64/pull/2040#issuecomment-8106212855)
reached only 5.4% compiled and missed both compiled-execution checks.
The [original conditions](https://github.com/boburning/pinch64/blob/a1e111e6871af6479dbe946aa1b126d616b2288e/docs/audits/2026-12-26-native-runtime-inventory.md#public-trial-acceptance)
survived the port. The [current verdict](../../crates/pinch64-program/src/native.rs)
and [public controls](../../crates/pinch64-program/tests/native.rs)
check agreement, actual execution and replay separately. Keep timing
evidence separate from a trial pass.
