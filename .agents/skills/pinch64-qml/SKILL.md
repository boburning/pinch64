---
name: pinch64-qml
description: "Implement or review Pinch64 Qt Quick interactions involving reactive state, bindings, focus, dialogs, delegates or the native player bridge. Use for concrete QML behavior and integration defects; spelling changes, generic Rust work and guest-renderer semantics alone do not need it."
---

# Review the native Qt Quick interaction

Use [the configured Qt build and QML tools](../../../frontend/qt/README.md#edit-and-check-qml)
and [frontend qualification](../../../docs/TESTING.md#frontend-integration-qualification).
Preserve the existing product/brand and machine/host boundary. Inspect the
affected interaction, not every QML file.

1. Trace the user action through the semantic control, QML state, C++ bridge
   and worker response. Identify which layer owns the observable failure.
   A direct session call cannot prove actual keyboard/controller/picker routing.
2. Trace bindings and notifications in both directions. An imperative value
   assignment replaces a binding; retain declarative state ownership or restore
   an intentional binding with `Qt.binding`. A `readonly` property can contain
   a reactive binding: it is not automatically a one-time cached calculation.
   Check pending, refusal, failure and retry transitions, not just success.
3. Inspect actual `activeFocus`, window activation, modal ownership and accepted
   key events. Test opening, closing and asynchronous completion; restore focus
   to a live enabled control. Avoid letting the confirming input leak into play.
   Preserve accessible names/actions and keyboard reachability.
4. Where used, inspect Loader readiness/error/lifetime and stale callbacks;
   inspect model role identity and pooled delegate state. Check real geometry,
   visibility and layout ownership before attributing missing output to the GPU.
   Do not introduce Loader, a new Controls style or component extraction without
   a concrete benefit.
5. Run the configured `pinch64_qmllint` target and inspect the JSON target's
   per-file warnings when relevant. Use the same SDK and generated type metadata
   as the player. Rebuild C++/module changes and use the existing native workflow
   for behavior. If the SDK/display is unavailable, report static evidence and
   the specific native check still needed; do not call a mock native qualification.

For a performance suspicion, profile the affected interaction first. Clipping
and ordinary item opacity do not universally create offscreen render passes;
layers and the actual scene-graph backend matter. Keep QML/UI measurements
separate from guest RDP/VI work.

Verify uncertain API behavior in the applicable Qt documentation:
[bindings](https://doc.qt.io/qt-6/qtqml-syntax-propertybinding.html),
[readonly properties](https://doc.qt.io/qt-6/qtqml-syntax-objectattributes.html#read-only-properties),
[focus](https://doc.qt.io/qt-6/qtquick-input-focus.html),
[clipping](https://doc.qt.io/qt-6/qtquick-visualcanvas-scenegraph-renderer.html#clipping),
and [item/layer opacity](https://doc.qt.io/qt-6/qml-qtquick-item.html#layer-opacity-vs-item-opacity).
Report concrete defects and the smallest useful repair; lint is supporting evidence.

Adapted from The Qt Company's `qt-qml` at
`6b14b705c2cda548cf7d40d0473320ffea5bb642`; see
[provenance and changes](../../../docs/SKILLS.md#third-party-provenance)
and the retained [BSD-3-Clause license](LICENSE.txt).
