---
name: pinch64-divergence
description: "Investigate reproducible CPU, RSP, execution-engine or restore disagreements in Pinch64. Use for a wrong guest observation, transient mismatch or backend continuation defect. Localize the first supported difference with bounded evidence; ordinary refactoring and documentation edits do not need this skill."
---

# Investigate a guest divergence

Start from the failing command, exact source/build and public input identity.
Use [case results](../../../cases/README.md#command) for declared cases or
[reference diagnostics](../../../docs/REFERENCE_DIAGNOSTICS.md) for a directed
machine test. Read only the relevant contract, source and result fields.

1. Establish what failed. Check the actual stop, required comparisons, executed
   backend and omitted observations. A `first_mismatch` is the first failed
   **declared comparison at its observation boundary**, not the first bad
   instruction. Check the fixture's derivation before blaming the engine.
2. Align the compared runs at the same guest boundary and input schedule.
   Separate different initial state, content, execution coverage or unsupported
   work from a semantic disagreement. An equal final digest does not rule out
   a wrong intermediate observation. Shared lowering is not an independent oracle.
3. Narrow the interval between the last agreeing and first disagreeing
   observation. Prefer existing bounded execution and checkpoints; if restore is
   unavailable or unqualified for this path, replay the same cold start. For
   cases, use `--trace-from-retired N --trace-budget N`; PC traces identify
   executed locations, not register/memory effects. Add the smallest missing
   observation at its owning test boundary instead of dumping every step.
4. At the suspect instruction/event, derive the expected operands, width,
   extension, address view, delay-slot/exception state and ordered effects.
   Distinguish a before-effect exit from a partially committed operation.
   Compare continuation as well as the stop. Use the relevant
   [independent expectation rules](../../../docs/TESTING.md#evidence-and-independent-expectations).
5. For IR/native/prepared code, inspect actual entered work, fallback reasons,
   instruction visibility, mapping/overlay lifetime and stale links under the
   [shared execution contract](../../../docs/ARCHITECTURE.md#shared-compiler-and-code-lifetime).
   A guard after an incorrect effect cannot repair it; a resumed prefix must not
   repeat effects. Keep unsupported future paths explicitly unqualified.

Preserve the smallest public reproduction, the last agreeing/first differing
observations, expectation provenance and rejected explanation. After a fix,
exercise the affected boundary and a meaningful negative control. Report a
localized interval or missing observation honestly when the first cause is not
established. Use the existing issue/PR for handoff.
