## Problem and resulting behavior

Explain why this change is needed, what changes, and any material limitation.
Link the issue/work-package ID. Use `Refs #…` while acceptance evidence remains;
use closing keywords only when the issue's acceptance is satisfied by this change.

For dependency or infrastructure changes, explain the concrete need, existing
capability inspected, selected approach, work removed or made safer, and affected
ownership/compatibility boundary. Identify consequential features/native inputs,
retained patches with their removal conditions, and superseded paths removed.
For updates, add the relevant upstream references, integrity and compatibility
findings, and any material opportunity deferred. Keep the evidence proportional
under the [dependency maintenance policy](https://github.com/boburning/pinch64/blob/main/docs/DEPENDENCIES.md#updates-and-verification).

For a material tradeoff, identify the protected contract, credible baseline,
measured benefit/costs or remaining uncertainty, decision, and fallback or
reconsideration condition. Follow [the accepted tradeoff policy](https://github.com/boburning/pinch64/blob/main/docs/DEVELOPMENT.md#resolving-tradeoffs).

## Verification

Record the commands/cases actually run, results, relevant host/backend scope, and
unavailable evidence. Distinguish merge readiness from feature/release acceptance.
Explain why the chosen checks address the affected contracts.

For changed behavior, identify the source of consequential expected results and
remaining uncertainty. Call out changes to assertions, fixtures, tolerances, check
selection, failure handling, or acceptance requirements; explain their independent
justification and any evidence gap. A test/harness repair must preserve the behavior
that still needs verification.

## Independent review

State the review depth and briefly explain the consequences or uncertainty that
justify it. For independent review, record the non-writing reviewer identity and
model, requested native effort, reported effective settings verbatim or unreported
(mark an unmapped scale "scale not mapped"), exact reviewed commit and target base,
material findings and repairs, and outcome. Link existing evidence where practical.
Identify the accepted policy base governing this PR, including when changing the
policy itself. See [independent review](https://github.com/boburning/pinch64/blob/main/docs/DEVELOPMENT.md#independent-review).

## Integration and handoff

Record the guarded candidate head and verified merge commit after merging. Preserve
outstanding acceptance work and evidence in the linked issue/Project. Report
cleanup separately, retaining any resource whose ownership or safety is uncertain.
