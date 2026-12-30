<!-- Use a descriptive title. The title and body become the squash commit. -->

## Change

What was wrong, what changes and what must still work? Link the owning
issue or package (`Refs #…` while acceptance remains open). Include material
tradeoffs, dependency decisions and limits where relevant. For a repair of a
defect that a known earlier PR introduced, add `Caused-by: #NUMBER` on a line
of its own after a blank line.

## Verification

Give the actual checks, expected-result sources, results and gaps.
Justify any change to [validation or acceptance](https://github.com/boburning/pinch64/blob/main/docs/TESTING.md#validation-integrity).
If guidance changed, check the affected [source](https://github.com/boburning/pinch64/blob/main/docs/README.md#keeping-guidance-current),
links and examples.

## Review

Explain why the depth fits the risk. Record or link the
[assessment](https://github.com/boburning/pinch64/blob/main/docs/DEVELOPMENT.md#independent-review)
here or in the PR conversation, including any reassessment of the final head.
For an inert change, explain why delivery-owner review suffices.

<!-- After merge, record integration and cleanup in a PR comment and acceptance on the issue. -->
