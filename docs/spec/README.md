# Behavior catalogue for the December 24 architecture study

Use the [task index](../README.md) for current contracts and
[tests](../TESTING.md#evidence-and-independent-expectations) for evidence.
The [proposal](../audits/2026-12-24-architecture-proposal.md) used the
**358-scenario** snapshot below. No runner executed it and no tag
certifies support. The [assessment](../audits/2026-12-24-architecture-assessment.md#6-the-gherkin-catalogue)
explains the coverage and gaps.

## Revisions

| Revision | What it is |
| --- | --- |
| [`640733e0`](https://github.com/boburning/pinch64/tree/640733e080e4f3fd8c6d00307810948d37021b34) | The `main` that the guides and code were read at, December 24, 2026 |
| [`74a085d7`](https://github.com/boburning/pinch64/tree/74a085d739b66038a4126864a082b7bbd8ef3d79/docs/spec) | The catalogue that the architecture proposal was derived from: 358 scenarios. Use this link to reproduce it |
| [`d28a89f6`](https://github.com/boburning/pinch64/commit/d28a89f68d35f57d91d9ae61284b5522c6a18a8b) | Correction: a cancelled open and a late Escape are two scenarios |
| [`1fed32ca`](https://github.com/boburning/pinch64/commit/1fed32ca78444367c3e30cc8bcdb4b302d107d27) | Later behavior: the save versions kept since #1959 |
| [`59e4b081`](https://github.com/boburning/pinch64/commit/59e4b081fa5ddfeb5f2522fc3bab04f9c7b3c3a7) | Correction: an old invitation, a late Escape and the limits of save history |
| [`566a9bea`](https://github.com/boburning/pinch64/tree/566a9bea66648dc509f3b03062d67cffcb559476/docs/spec) | First merged catalogue with corrections, 359 scenarios |
| [`7423edde`](https://github.com/boburning/pinch64/tree/7423edde13e46f16a7d193fece65bbe29f4d6593/docs/spec) | Last working copy, 404 scenarios. Partial edits mixed revisions. |

Each tree includes the files, source comments and tag key. To inspect
the study input locally, fetch the original topic commit if missing
from your clone. The squash on `main` includes later changes.

```sh
git fetch origin 74a085d739b66038a4126864a082b7bbd8ef3d79
git ls-tree -r --name-only 74a085d7 -- docs/spec
git show 74a085d7:docs/spec/launch-and-profile.feature
```

Change current contracts and their checks in place. Leave these snapshots
fixed. A new investigation can take a fresh reading at one named revision.
