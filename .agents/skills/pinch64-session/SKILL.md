---
name: pinch64-session
description: "Qualify an isolated Pinch64 diagnostic or player session, or investigate renderer, input, save and restore failures across guest/host boundaries. Use for reproducible run evidence and safe recovery; pure CPU semantics, generic UI styling and ordinary docs edits do not need this workflow."
---

# Qualify a session and its observations

For [cross-host checks](../../../docs/TESTING.md#verify-a-change-on-another-host),
verify the source and launched artifact. Select the path for the claim using the
[agent-control qualification table](../../../docs/TESTING.md#agent-control-and-reproduction-qualification).
For public headless diagnostics, start at [cases/README.md](../../../cases/README.md).
For actual player interactions, use the existing
[SDL endpoint](../../../crates/pinch64-desktop/README.md#agent-control) or
[Qt native workflow](../../../frontend/qt/README.md#build-and-stage).

1. Declare public content, build, completion, required capabilities and the
   observation that would fail. Give this session its own profile, outputs,
   writable media and local endpoint where used. Preserve originals. A missing
   renderer or controller is unavailable coverage, not successful fallback.
2. Execute a bounded condition and observe completion. For cases, inspect
   outcome, backend, completion and performed/unavailable comparisons; also run
   the committed mismatch control. Process success alone is insufficient.
   For player input, distinguish command receipt, applied state and the guest's
   sampled input. Use readiness/consumption rather than arbitrary sleeps.
3. Associate each observation with the session, generation, guest boundary and
   stage. RDP readback, VI scanout, composed window and presented output are
   distinct. Guest PCM is not host audio delivery. A pre-restore image cannot
   explain a post-restore window without fresh matching evidence.
4. For graphics faults, select the smallest existing renderer fixture before
   adding capture machinery. Use [Vulkan validation/capture](../../../docs/DEVELOPMENT.md#vulkan-validation-and-capture)
   for API/synchronization evidence; record actual device and imported/mirrored
   memory mode. Lavapipe is software Vulkan evidence. RDP/VI coherence and
   restored resource lifetimes still need their own observations.
5. For save/restore faults, check the real caller's outcome and the current
   unsaved session before retrying. A failed reconstruction must not silently
   replace current progress or report success. Qualify preserved/recoverable
   state and stale work rejection under the
   [restore contract](../../../docs/ARCHITECTURE.md#graphics-restore-and-persistence).
   Ordinary-save durability needs a normal commit and cold reopen; a snapshot
   or diagnostic dump does not prove it. Keep recovery exports separate from
   original/live saves and exercise refusal at the owning storage boundary.

Preserve compact expected/actual results and a replay command with all overrides.
Repeat a failing public scenario in a second isolated session before claiming a
working handoff. Reuse valid observations from overlapping investigations of the
same artifact; replay the affected failure rather than repeating unrelated
positive qualification. Prefer existing reproduction commands; add a wrapper
only when a specific handoff requirement cannot be met by those commands.
Release held input and stop only owned resources. Report actual
host/backend scope, missing observations and pending qualification in the owning
issue/PR; keep future emulator capabilities out of today's prerequisites.
