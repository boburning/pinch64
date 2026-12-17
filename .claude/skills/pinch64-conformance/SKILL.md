---
name: pinch64-conformance
description: "Derive an independent hardware expectation for disputed N64 CPU, RSP or device behavior or a hardware regression test."
---

# Derive a conformance case

Choose the smallest observation that separates plausible interpretations,
including state that must stay unchanged. Find its owner in
[reference diagnostics](../../../docs/REFERENCE_DIAGNOSTICS.md) or
[modeled profiles](../../../docs/ARCHITECTURE.md#modeled-machine-profiles).
Use the existing test or [case format](../../../cases/README.md).

**Derivation.** Prefer pinned manuals, hardware probes or original research.
Record revision, CPU versus RSP, mode, endianness and relevant timing assumptions.
Check comparator lineage for shared sources. Before changing behavior, show
literal values or independent invariants with enough arithmetic or byte ordering
to audit them. Keep the production algorithm out of the expectation. Distinguish
measurements, documentation, inference and regression-only evidence.

**Observation boundary.** A direct loader can stop before a fault without
delivering a COP0 exception. For delay-slot faults, check retirement, live
branch/slot state and memory across failure and the claimed continuation.
Device timing needs ordered guest observations beyond register values or host time.

**Validation.** Exercise the public fixture and a separate negative control
such as a wrong literal. Confirm the intended assertion rejects it and retain
the valid expectation under [validation integrity](../../../docs/TESTING.md#validation-integrity).
Report the derivation, commands, outcomes and unresolved conflicts on the owning
issue. Stop expanding the case once it distinguishes the disputed behavior.
