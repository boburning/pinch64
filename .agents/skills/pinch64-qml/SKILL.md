---
name: pinch64-qml
description: "Inspect the existing Qt Quick baseline for behavior preservation or retirement during the Slint migration."
---

# Check a Qt Quick interaction

The [approved Slint migration](../../../docs/SLINT_MIGRATION.md#immediate-runner-direction)
supersedes new Qt product work. Use this workflow to understand or reproduce
the existing baseline and transfer retained behavior; it does not authorize
Qt features, bridge expansion or more Qt-only qualification. Retarget active
claims through [#370](https://github.com/boburning/pinch64/issues/370).

Trace the affected action from semantic control through QML, C++ and worker
response. Direct session calls bypass keyboard, controller and picker routing.
Preserve product styling and the machine/host boundary.

- **State and retry.** Trace bindings and notifications through pending, refusal,
  failure and retry. Imperative assignment replaces a binding. Keep ownership
  declarative or restore the binding with `Qt.binding`. A `readonly` property
  can still react to changes.
- **Focus and dialogs.** Check window activation, `activeFocus`, modal ownership
  and accepted keys across opening, closing and async completion. Return focus
  to a live enabled control, preserve accessible actions, names and keyboard
  access, and prevent confirming input from leaking into play.
- **Missing or stale content.** Check geometry, visibility, layout ownership,
  Loader readiness, errors and stale callbacks, model roles and pooled delegate
  state where applicable.
- **Performance.** Profile the interaction separately from guest RDP/VI work.
  Clipping and ordinary opacity alone do not imply offscreen rendering.
  Check layers and the actual scene-graph backend.

For a migration-related baseline check, run
[configured pinch64_qmllint](../../../frontend/qt/README.md#edit-and-check-qml)
with the player's SDK and generated types. Inspect per-file JSON warnings
as needed. Rebuild changed C++ or modules and verify behavior through the
[native frontend](../../../docs/TESTING.md#frontend-integration-qualification).
If SDK or display access is missing, separate static findings from pending
native checks.

Verify uncertain API behavior in the applicable Qt documentation:
[bindings](https://doc.qt.io/qt-6/qtqml-syntax-propertybinding.html),
[readonly properties](https://doc.qt.io/qt-6/qtqml-syntax-objectattributes.html#read-only-properties),
[focus](https://doc.qt.io/qt-6/qtquick-input-focus.html),
[clipping](https://doc.qt.io/qt-6/qtquick-visualcanvas-scenegraph-renderer.html#clipping),
and [item/layer opacity](https://doc.qt.io/qt-6/qml-qtquick-item.html#layer-opacity-vs-item-opacity).
Report retained behavior, concrete migration obligations and supporting evidence.

Adapted from The Qt Company's `qt-qml` at
`6b14b705c2cda548cf7d40d0473320ffea5bb642`; see
[provenance and changes](../../../docs/SKILLS.md#third-party-provenance)
and the retained [BSD-3-Clause license](LICENSE.txt).
