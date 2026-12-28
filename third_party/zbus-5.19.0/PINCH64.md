# zbus 5.19.0 for the Linux desktop

The Pinch64 desktop integration owner maintains this temporary
[RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html)
backport. The published fix is in [zbus 6.9.0](https://github.com/z-galaxy/zbus/releases/tag/zbus-6.9.0).
Slint 1.19.1, AccessKit Unix 0.24.2 and AT-SPI 0.13 still require 5.x.
The root Cargo patch supplies this library to those callers and to
Pinch64. Keep the upstream version for dependency resolution. The
[package inventory](../../tools/package/package_inputs.py) identifies
the patched source separately.

## Source and changes

Start with the [crates.io archive](https://static.crates.io/crates/zbus/zbus-5.19.0.crate)
from [upstream revision 7518d73](https://github.com/z-galaxy/zbus/tree/7518d73db4dbf830ec1c9c43865bf8aeae9a8ffd/zbus).
Its SHA-256 is
`5db4be7c075cb421e4b7ee645541604239bd243ba7c357511f4ff3a74b555907`.

- Copy `src/`, `README.md`, the [MIT license](LICENSE) and the normalized
  `Cargo.toml`. Keep the library features and dependency declarations.
  Remove examples, test and benchmark targets and dev dependencies.
  Set `publish = false` and replace the generated file's introductory note.
- The only modified Rust files are [field_code.rs](src/message/field_code.rs)
  and [fields.rs](src/message/fields.rs). Apply the rule from
  [upstream #2251](https://github.com/z-galaxy/zbus/pull/2251)
  in the 5.x Serde decoder. Preserve zero as an error and distinguish future
  codes from the known fields. Read the complete typed value before ignoring
  an extension. Known values still go through their existing checks.
  See the [D-Bus header field table](https://dbus.freedesktop.org/doc/dbus-specification.html#message-protocol-header-fields).
- This note is the only added file. The [CI check](../../tools/ci/local_patches.py)
  pins the patched tree and watches the upstream advisory directory for
  changes. Build from the repository root with the locked workspace.
  [Linux tests](../../crates/pinch64-slint/src/dbus_tests.rs) exercise
  the linked decoder.

## Removal

Recheck [#2200](https://github.com/boburning/pinch64/pull/2200) on a
compatible upstream fix or desktop update and by January 3, 2027.
Remove this directory, the Cargo patch and its specific CI and packaging
handling when **all** callers resolve to supported, fixed registry sources.
Verify the resolved graph, Linux desktop settings, idle inhibition and
accessibility, the package notices and offline source rebuild.
