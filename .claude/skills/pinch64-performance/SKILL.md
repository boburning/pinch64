---
name: pinch64-performance
description: "Attribute a measured slowdown or assess whether benchmark evidence supports adopting a Pinch64 optimization."
---

# Assess a performance claim

Use the [measurement contract](../../../docs/TESTING.md#measurement-and-control-evidence)
and [build comparison guide](../../../tools/bench/README.md#compare-builds).
On shared PCs observe [leases and deferral](../../../tools/bench/README.md#coordinate-a-shared-windows-benchmark-host).

**Artifact identity.** Record revisions, build options, executable and input
digests, host, backend, driver and settings. Isolate Cargo output and intermediate
directories per checkout and stage immutable successful builds. Identical binary
hashes cannot establish a code-change speedup.

**Equivalent work.** Match completion, guest ticks, completed VI fields,
workload markers, correctness and continuation. Requested fields, presented
frames and host latency measure different things. Verify native work and
fallback for JIT claims. Keep headless rates separate from gameplay FPS.

- For same-engine comparisons use the [benchmark harness](../../../tools/bench/bench.py)
  with an affected public control and workload-appropriate timeout. Inspect
  JSON fingerprints, samples, ordering and output comparisons.
- Across reference and native engines use the [native diagnostic](../../../docs/TESTING.md#opt-in-cranelift-cpu-diagnostic).
  Preserve guest comparisons and identify engine-specific counters.
- For Slint, [compare paced sessions](../../../tools/bench/README.md#compare-paced-sessions)
  from fresh launches. A [diagnostic preview](../../../tools/bench/README.md#slint-diagnostic-reports)
  can affect later redraws. Label [Windows intervals between reports](../../../tools/bench/README.md#measure-a-continuous-installed-windows-interval)
  as instrumented. Keep worker time, wall time and delivered audio separate.
- To isolate cost, profile separately from timing. Target the suspected work
  or wait. Match instrumentation, pacing, cold/warm state and workload order.
  Repeat a same-binary control if host noise could explain the difference.

Compare against the fastest qualified complete baseline, including existing
idle shortcuts, and the affected player workload where available. Report samples,
uncertainty and missing coverage. Recommend adoption, narrowing, deferral or
rejection within that scope. Preserve comparison fields and disclose player
regressions even when synthetic results improve.
