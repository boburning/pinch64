# rfd 0.18.0 native Wayland portal export cleanup

Temporary desktop integration patch for [#2261](https://github.com/boburning/pinch64/issues/2261), using the same MIT crate version. The upstream native Wayland parent feature exports a surface with a guest/foreign Wayland connection whose strong owner is released before the portal finishes; destroying the proxy without a live backend cannot send the protocol export destructor. On the feature-only diagnostic [#2271](https://github.com/boburning/pinch64/pull/2271), the [native trace](https://github.com/boburning/pinch64/issues/2261#issuecomment-8135366400) showed four successful exports and imports and zero `zxdg_exported_v2.destroy` requests. This is not the distinct exporter or importer destruction.

## Source and changes

- [crates.io archive](https://static.crates.io/crates/rfd/rfd-0.18.0.crate), upstream [2d35d7d0](https://github.com/PolyMeilex/rfd/tree/2d35d7d07ab4d021ca92e5378ae0e6ed5fbf8d01), SHA-256 `c4b9d4857b10297ffb0f64cae711e983a7aeaee561848d56d429d3858bd8ed93` from the original Cargo.lock.
- Copy the runtime `src/`, `build.rs`, README, MIT LICENSE and normalized Cargo.toml; keep all runtime code/targets, features, dependency declarations and the nested portal-window MIT notice. Remove examples and dev dependencies and set `publish = false`.
- Change only `src/backend/xdg_desktop_portal/window_identifier/wayland.rs`: keep the foreign `Connection` with `WaylandWindowIdentifier` until the protocol export destructor is sent and the shared display is flushed. If export roundtrip fails or supplies an empty token, destroy the export and return no parent. Pinch64 still owns the real Slint/Winit window across the dialog lifetime. The foreign connection wrapper does not own or disconnect that display.
- The workspace Cargo patch resolves one source, and the direct version is pinned until removal. Linux alone selects the Wayland feature. The existing local-patch CI and package inventory record the tree and monitor upstream RustSec notices, including a newly appearing rfd notice. Windows retains the upstream backend and existing feature graph.

## Removal

The desktop integration owner should remove this temporary patch, direct pin, and patch-specific inventory/advisory entries when a compatible fixed registry release demonstrates the same actual repeated export/import/destructor order, dialog behavior and fallback. Recheck upstream in regular dependency maintenance. Retest Linux/XWayland and Windows chooser behavior and offline package/source notices. Until then keep the patch reviewed and do not update its copied manifest independently.
