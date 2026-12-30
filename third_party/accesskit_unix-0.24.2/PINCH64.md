# accesskit_unix 0.24.2 registration order

Temporary Apache-2.0 desktop repair for [#2547](https://github.com/boburning/pinch64/issues/2547). Upstream announces the application to the accessibility registry before it can answer questions about it. Orca asks at once and waits for each answer, up to 15 seconds just after an application starts. It then says nothing about the window, and drops the focus changes that arrived meanwhile.

Two steps in `Bus::new` and `Bus::register_root_node` cause it:

- The first `object_server()` call only spawns zbus's dispatch task. A method call that the socket reader receives before that task subscribes has no receiver and is discarded without a reply. In a recorded silent start, the registry's `Set` of the application ID and Orca's `GetApplicationBusAddress` and `GetRole` arrived within 0.6 ms of `Embed` and stayed unanswered until the player closed.
- The root's `Accessible` and `Cache` interfaces are registered after `Embed` returns. A question in between gets `UnknownInterface`.

## Source and changes

- [crates.io archive](https://static.crates.io/crates/accesskit_unix/accesskit_unix-0.24.2.crate), upstream [6d0a5fef](https://github.com/AccessKit/accesskit/tree/6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8/adapters/unix), SHA-256 `f3306042385f495780540ed0689c8caf3b976b13a6caccda93be9b745417060e` from the original Cargo.lock.
- Copy `src/`, README and the normalized Cargo.toml with every feature and dependency declaration. Set `publish = false`. Omit the changelog and the crate's own lockfile.
- The archive has no license files. Pinch64 selects Apache-2.0 and adds its text as `LICENSE-APACHE`. `src/executor.rs` derives from zbus, so `LICENSE-zbus` is the MIT notice from the zbus 5.19.2 archive.
- `src/atspi/bus.rs` is the only changed source file. The connection builder serves the `Application` interface, so it returns only once zbus receives calls. The root's `Accessible` and `Cache` interfaces are registered next, and `Embed` comes last. There is no delay or retry.
- A client can now ask for the root's parent before the reply to `Embed` is handled, and Orca kept a null parent in one of 24 trial sessions. The patch therefore names the registry's owner as the parent beforehand. That is what `Embed` returns. If the registry is not running yet, `Embed` starts it and sets the parent.

`dbus_tests::registration` in `pinch64-slint` plays the bus and the registry. It asks about the application right after `Hello`, and for the root's role and parent from inside `Embed`. The published crate fails it every time. Without the first part of the repair alone, a few runs in a hundred still pass, because the discarded call is a race.

## Removal

The desktop accessibility owner should recheck upstream during dependency maintenance, together with Slint and accesskit_winit. Remove the patch and its inventory and advisory entries when a compatible release passes the registration test at least 40 times in a row, and keep the test. Then repeat fresh starts with Orca on a busy computer, since a single quiet start usually succeeds even without the repair. Keep the copied manifest under review until removal.
