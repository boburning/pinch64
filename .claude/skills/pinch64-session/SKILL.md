---
name: pinch64-session
description: "Qualify a public diagnostic or player session, reproduce gameplay or trace graphics, input or save recovery failures across guest and host."
---

# Qualify a session

Identify content, build, required capabilities, bounded completion and the
observation that would fail. Isolate profiles, outputs, writable media and
local endpoints. Preserve originals. Verify [cross-host artifacts](../../../docs/TESTING.md#verify-a-change-on-another-host)
when applicable. Report missing capabilities as coverage gaps.

Choose the [observation path](../../../docs/TESTING.md#agent-control-and-reproduction-qualification)
for the claim. Match evidence by session, generation, guest boundary and stage.

- **Public diagnostics.** For [cases](../../../cases/README.md), inspect outcome,
  executed backend, completion and performed or unavailable comparisons.
  Run the committed mismatch control too.
- **Repeatable gameplay.** Prefer a focused probe, script or isolated save
  when sufficient. For costly navigation, consider an [archived TAS](../../../tools/bench/README.md#test-gameplay-with-a-tas-recording).
  Verify delivered inputs, timing and the effect of a control separately.
  Establish hardware expectations independently of the recording.
- **Player interaction.** Exercise the [Slint controls](../../../crates/pinch64-slint/README.md#controls)
  with the [frontend checks](../../../docs/TESTING.md#frontend-integration-qualification).
  For a package claim, [verify the installed player](../../../tools/package/README.md#verify-the-installed-player).
  Check focus, modal state and readiness on the affected adapter. Distinguish
  command receipt, applied state and guest sampling. A semantic test cannot
  establish native event delivery. The [SDL endpoint](../../../crates/pinch64-desktop/README.md#agent-control)
  covers diagnostics. Guest PCM alone cannot establish host audio delivery.
- **Graphics.** Compare fresh RDP readback, VI scanout, composed window and
  presentation within the same generation. Start with the smallest renderer
  fixture. For [Vulkan validation](../../../docs/DEVELOPMENT.md#vulkan-validation-and-capture),
  record device and imported or mirrored memory. Lavapipe covers software Vulkan.
  Verify coherence and restored resource lifetimes separately.
- **Save and restore.** Check the real caller's result and unsaved progress
  before retrying. Report failed reconstruction and [preserve or recover
  pre-attempt progress](../../../docs/ARCHITECTURE.md#player-workflows-and-host-boundaries).
  Verify recovery and stale work rejection under the
  [restore contract](../../../docs/ARCHITECTURE.md#graphics-restore-and-persistence).
  Prove ordinary durability by normal commit and cold reopen. Separate recovery
  exports from live saves and test refusal at the storage boundary.

Release held input and stop only owned resources. Record expected and actual
results, host/backend limits and an existing replay command with overrides.
Before claiming a working handoff, reproduce the public failure in a second
isolated session. Reuse valid same-artifact evidence for unaffected checks.
