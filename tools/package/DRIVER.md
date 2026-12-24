# Pinch64 Vulkan driver check

Extract the entire archive to a new writable folder on the matching x64
system. Use a trusted build and check its archive SHA-256 against the
builder's receipt. Keep the files together.

- On Windows run `driver-check.exe` in the extracted folder. The archive
  includes the Visual C++ runtime.
- On Linux extract with `tar -xzf ARCHIVE` and run `./driver-check` there.
  Use a system with glibc, libstdc++ and libgcc meeting the symbol versions
  under `runtime_floor` in `MANIFEST.json`.

Use an installed Vulkan loader and driver. No SDK, developer tools,
ROM, account or network connection is needed. Run from a terminal to
see progress. The runner accepts no game or capture inputs.

## Read the result

Each run creates a new `pinch64-driver-*.json` next to the runner. Inspect
it before sharing. It contains the build, OS, device and driver strings,
renderer profiles, outcomes and a short first error. Nothing is uploaded.
Keep the report with the archive digest. If reporting a result, also
identify the host CPU, graphics card variant, driver package and who ran it.
Include the OS build if the version was unavailable to the runner.

The runner checks one named integration test per process, serially, with
a 60-second deadline each. On timeout it requests termination and allows
up to two seconds to confirm exit. If exit is uncertain the remaining
tests fail without starting. It clears renderer debug and path overrides.
The first pass allows the normal choice of imported or mirrored RDRAM.
The second requires mirroring. Compare the recorded devices for both
passes. Each row's `observations` lists zero-based indices into the report's
`observations` array in creation order. A repeated index means two renderers
gave the same device report or setup error.

`executed` counts named tests with a single completed harness outcome,
including setup failures. `passed` requires every assertion and the expected
renderer observations. `unsupported` records a missing Vulkan loader,
device or required capability. Missing files, wrong digests, missing or
ignored tests, timeouts, assertion failures and unexpected renderer paths
count as `failed`. A missing shared file such as a notice or runtime DLL
invalidates the package. Any non-pass gives a nonzero exit. Check `first_problem`
and the individual results.

## Coverage

`MANIFEST.json` lists the exact tests, expectations and limits. Find the
original assertions and sources at the recorded commit in
`crates/pinch64-rdp/tests/<binary>.rs`. They exercise the standalone
Vulkan renderer at native 1×. The guest cases use an authored reference CPU
program and the fixture's own memory transfers. A selected shader path
does not show which optional operations a game exercised.

Keep software Vulkan results separate from hardware results. These checks
cover the reported fixtures on the selected devices. Player presentation,
frontend-negotiated devices, full-machine restores, sustained play and
other drivers need their own evidence.
