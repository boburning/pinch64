---
name: pinch64-conformance
description: "Derive independent N64 hardware expectations and focused regression cases for Pinch64 when semantics are uncertain, sources disagree, or a regression needs a hardware basis. Use for CPU/RSP/device behavior, not generic Rust unit tests or routine test maintenance."
---

# Derive a conformance case

Locate the existing owner through [reference diagnostics](../../../docs/REFERENCE_DIAGNOSTICS.md)
and [modeled profiles](../../../docs/ARCHITECTURE.md#modeled-machine-profiles).
Use the repository's existing test or [case format](../../../cases/README.md);
do not introduce another harness merely to express expectations.

1. Write the discriminating observation first: which concrete values or ordered
   effects would separate the credible interpretations? Choose a small input
   that exercises the disputed width, sign, address, event or boundary. Include
   the unchanged state that a forbidden side effect would corrupt.
2. Inspect the applicable primary manual section, versioned hardware probe or
   original research. Trace a comparator's source lineage before treating two
   implementations as independent confirmation. Record source revision and
   applicability, including CPU/RSP distinction, mode, endian state and timing
   assumptions. Use the project's existing pinned research where applicable.
3. Derive literal expected values or independent invariants before changing
   production behavior. Show enough intermediate arithmetic/byte ordering to
   audit the result. Do not call the production helper or copy its algorithm
   to compute the expected answer. Label documentation-derived, measured,
   inferred and regression-only claims accurately.
4. Match the loader and observation boundary to the claim. A direct-load
   diagnostic may stop before a fault without modeling COP0 exception delivery.
   A peripheral register test does not establish transfer timing. Preserve
   conflicting or missing evidence instead of choosing whichever passes.
5. Exercise the public fixture and a focused negative control: wrong literal,
   omitted required observation, or a temporary defective behavior in an owned
   test checkout. A setup failure is not rejection by the relevant assertion.
   Preserve the valid expectation and keep the control separate from production.

For a delay-slot fault, inspect retirement, live branch/slot state and relevant
memory before and after failure, then test the claimed continuation. For device
work, inspect ordered guest observations rather than host sleep duration.
Follow [validation integrity](../../../docs/TESTING.md#validation-integrity)
and stop extending the case once it distinguishes the disputed behavior.

Deliver the case/source change with its compact derivation, exact commands,
outcomes and evidence limits. Leave hardware uncertainty visible on the owning
issue; continue work that does not depend on resolving it.
