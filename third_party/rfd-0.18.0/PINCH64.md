# rfd 0.18.0 native Wayland portal lifetime

Temporary MIT desktop integration patch for [#2261](https://github.com/boburning/pinch64/issues/2261). Upstream drops the last strong reference to the guest Wayland connection before the portal finishes. The [native trace](https://github.com/boburning/pinch64/issues/2261#issuecomment-8135366400) showed four successful exports and imports and zero explicit `zxdg_exported_v2.destroy` requests. Destroying the exporter or importer serves a different purpose.

## Source and changes

- [crates.io archive](https://static.crates.io/crates/rfd/rfd-0.18.0.crate), upstream [2d35d7d0](https://github.com/PolyMeilex/rfd/tree/2d35d7d07ab4d021ca92e5378ae0e6ed5fbf8d01), SHA-256 `c4b9d4857b10297ffb0f64cae711e983a7aeaee561848d56d429d3858bd8ed93` from the original Cargo.lock.
- Copy the runtime `src/`, `build.rs`, README, MIT LICENSE and normalized Cargo.toml. Keep all runtime code/targets, features, dependency declarations and the nested portal-window MIT notice. Remove examples and dev dependencies and set `publish = false`.
- Keep the guest `Connection` with `WaylandWindowIdentifier` until explicit revocation and flush. If the export roundtrip fails or supplies an empty token, destroy the export, flush and return no parent. The guest backend never disconnects the window's display.
- [#2275](https://github.com/boburning/pinch64/issues/2275) addresses a separate lifetime. Each [new registry](https://wayland.freedesktop.org/docs/html/apa.html#protocol-spec-wl_display-request-get_registry) can leave a server resource until disconnect. `lib.rs`, `backend.rs` and `file_dialog.rs` expose an optional `WaylandDisplay` and `set_wayland_parent` for the Wayland portal backend. `backend/xdg_desktop_portal.rs` and `window_identifier/{mod,wayland}.rs` under that backend pass the owned parent through the existing dialog worker.
- The player supplies Winit's owned display and a fresh reference to the current window per request. The display keeps one lazy registry and queue. Refresh the live globals before rebinding, including after an absent exporter. Each export gets its own result. Release the queue lock before contacting the portal. Retain the window through the request, then release it. Drop the guest backend before its display owner.
- The workspace pins one reviewed source. Only Linux selects the Wayland feature. The Windows backend, package notices and RustSec monitoring stay in place.

## Removal

The desktop integration owner should recheck upstream during dependency maintenance. Remove the patch, direct pin, local API calls and patch-specific inventory and advisory entries when a compatible upstream release fixes #2261 and demonstrates the repeated export, import, response and explicit revocation sequence with working dialogs and fallback. Retest native Linux, X11, XWayland, Windows and offline package and source notices. Keep the copied manifest under review until removal.

At that upgrade, repeat the registry and resource check in #2275. If growth returns, reopen or continue #2275 separately. Registry reuse alone must never prolong this patch.
