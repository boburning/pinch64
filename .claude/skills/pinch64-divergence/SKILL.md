---
name: pinch64-divergence
description: "Localize a reproducible wrong guest observation or CPU, RSP, execution-engine or restore continuation mismatch."
---

# Investigate a guest divergence

Reproduce the failing command with the same build and public input.
For [cases](../../../cases/README.md#command), `first_mismatch` identifies
the first failed declared comparison at its observation boundary. Check the
fixture derivation, actual stop, executed backend and omitted comparisons
before attributing a fault to an instruction. For directed tests use
[reference diagnostics](../../../docs/REFERENCE_DIAGNOSTICS.md).

**Narrow the interval.** Align initial state, input schedule, execution coverage
and guest boundaries. Matching final digests can hide transient disagreements.
Between the last agreement and first difference, use qualified checkpoints or
replay the cold start. Case traces (`--trace-from-retired N --trace-budget N`)
pair PCs with pre-retirement counts. Check effects at the owning test boundary.

**Check the cause.** [Independently derive](../../../docs/TESTING.md#evidence-and-independent-expectations)
operands, widths, extension, address view, exception or delay-slot state and
ordered effects. Shared lowering cannot corroborate itself. Compare continuation
to distinguish before-effect exits from partial commits or repeated effects.

**For compiled paths**, inspect actual entry, fallback, instruction visibility,
mapping and overlay lifetimes and stale links under the
[shared execution contract](../../../docs/ARCHITECTURE.md#shared-compiler-and-code-lifetime).
A late guard cannot undo an incorrect effect.

Preserve the smallest public reproduction, interval, expectation source and
rejected explanation. Report missing observations when causality remains open.
After a fix, exercise the affected boundary and a meaningful negative control.
