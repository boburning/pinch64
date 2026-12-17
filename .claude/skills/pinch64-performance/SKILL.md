---
name: pinch64-performance
description: "Investigate a measured Pinch64 slowdown or proposed speedup, including CPU/RSP/native execution, renderer and host waits. Use when attributing cost or deciding whether to adopt an optimization. Ordinary implementation without a performance claim does not need this skill."
---

# Establish and explain a performance change

Use [measurement contracts](../../../docs/TESTING.md#measurement-and-control-evidence)
and the existing [benchmark tools](../../../tools/bench/README.md#compare-builds).
Keep profiling focused on the claimed workload and cost. On a shared PC, follow the
[lease and deferral guidance](../../../tools/bench/README.md#coordinate-a-shared-windows-benchmark-host).

1. Verify the artifacts before interpreting timing. Record source revisions,
   build options, executable and input digests, host/backend/driver and relevant
   settings. Follow the documented checkout-owned Cargo output **and intermediate**
   directories; stage immutable executables after successful builds. Different
   checkout names do not prove different binaries. Equal hashes cannot establish
   a code-change speedup.
2. Define equivalent guest work and completion. Count actual guest ticks,
   completed VI fields and observed workload markers separately from requested
   fields and presented frames. Check actual native work/fallback before making
   a JIT claim. Do not convert a headless rate into gameplay FPS or host latency.
3. Run an affected public control with matching correctness observations.
   Use the [benchmark harness](../../../tools/bench/bench.py) for same-engine
   comparisons. Check how the harness orders runs and compares outputs.
   Inspect binary fingerprints and timing samples in its JSON. Set a
   workload-appropriate host timeout. For reference/native
   comparisons use the [native diagnostic](../../../docs/TESTING.md#opt-in-cranelift-cpu-diagnostic),
   preserving guest comparisons while identifying engine-specific counters.
4. Separate profiling from timing. Use the smallest trace/profile that can
   disprove a bottleneck hypothesis; attribute execution, compilation, device
   scheduling, graphics, readback, presentation and waits as relevant. Keep
   instrumentation, pacing, cold/warm state and workload order equivalent.
   Repeat a same-binary control when host noise could explain the difference.
5. Compare the mechanism, fastest qualified complete baseline and affected
   player workload where available. Account for existing idle shortcuts and
   other common optimizations. Check correctness/continuation before retaining
   a faster path; do not relax comparison fields to obtain a win.

Report samples and uncertainty, not just the best run. Adopt, narrow, defer or
reject against the measured scope. A synthetic gain with a player regression
does not establish a general improvement. Record unavailable hardware/player
evidence without blocking independent, correctly scoped investigations.
