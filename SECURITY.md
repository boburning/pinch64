# Security policy

Report a suspected vulnerability privately through
[GitHub private vulnerability reporting](https://github.com/boburning/pinch64/security/advisories/new),
not in a public issue or pull request. Include the affected commit, the input or
steps that reproduce it, and the impact you observed.

Pinch64 is pre-release; only the current `main` branch receives fixes. Do not
attach copyrighted game images, firmware, or personal saves to a report.

The [architecture trust model](docs/ARCHITECTURE.md#untrusted-inputs-and-recoverable-failures)
covers guest content, host-owned data and executable artifacts. Before
publishing a supported release, document the supported versions, advisory and
fixed-artifact handoff, and the applicable upgrade or recovery path in the
release record.
