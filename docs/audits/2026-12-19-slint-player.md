# Standalone player behavior inventory

[Migration plan and acceptance IDs](../SLINT_MIGRATION.md#6-final-acceptance-matrix)
for [#370](https://github.com/boburning/pinch64/issues/370). The contract
below records the starting behavior for the single integration branch.
Use test and host evidence at the revision under review to decide acceptance.

## Inputs

Reviewed the [shipping Rust services](https://github.com/boburning/pinch64/tree/341e816202368597363320a095cc2a00ef580b11/crates/pinch64-qt/src)
and [window, keyboard, QML bindings and workflow tests](https://github.com/boburning/pinch64/tree/341e816202368597363320a095cc2a00ef580b11/frontend/qt)
at `341e8162`. The direction in #1575 and #1576 changed the roadmap and
workflow guidance without changing that code. The baseline includes
all three save exports. Check [dependencies](../DEPENDENCIES.md#standalone-player)
for the desktop graph and its licensing.

The shipping CPU is the reference implementation. Native RSP is enabled.
Exercise native CPU builds separately. Keep headless, SDL diagnostic,
libretro, core and standalone application ownership distinct.

A Qt 6.12.1 probe with the product identity compared the old default in
memory against the Windows LocalAppData known folder and the Linux XDG
data directory (including the home local-share fallback). Both append
`Pinch64` once, with that case. An explicit `--profile` selects the
directory itself. Preserve existing names, formats, locking, failures and
history in place. Check default lookup without loading a personal profile.
Use disposable profiles for all write and cold-reopen tests.

## Ownership and evidence

| Acceptance | Observable behavior and responsible code | Independent check |
| --- | --- | --- |
| A01–04 | The player crate owns typed session commands and observations. Slint owns CLI resolution, dialogs, controls, physical keys and presentation. | Compare target graphs, engine selection, installed profile roots and a fixture profile from the preceding format. |
| A05–06 | Window commands open raw images and ZIP members, cancel an opening, recover from a failed choice, pause, resume, end and reopen. Preserve CLI, drop and parented native selection. | Observe the actual filled image and pause overlay, exercise an obsolete selection, then check all SRAM bytes in two fresh processes with an additional guest action after reopening. |
| A07–09 | The main thread maps physical keys and pumps SDL. Preserve profile codes, four-port identity and hotplug, bindings, stick calibration, disconnect pause, rumble, expansion, overrides, inheritance and Pak choices. | Distinguish keypad and row releases. Hold input across focus, dialogs, menus and restores. Check the guest, persisted mappings and effective hardware. Use virtual devices where identified. |
| A10–11 | The worker owns save/Pak binding, media locks, writes, displaced histories, conflicts, retries, safe copies, copy and end, recovery, real-time clocks, temporary states, imports and exports. | Compare independent cartridge and Pak bytes, filenames, case and ports for Mupen64Plus, Project64 and RetroArch. Preserve mismatch and interrupted-write tests. Check the active session as well as disk before and after resolution. |
| A12–15 | The session publishes a bounded latest frame. Slint validates and copies RGBA into the 4:3 aperture. The audio queue operates independently. End and close must report authoritative persistence outcomes. | Check fill colors, field geometry, filtering, resize, fullscreen, minimize, timeline resets, unavailable guest Vulkan, software UI startup, audio recovery and delayed or failed completion on close. |
| A16–17 | Slint owns focus, contrast, accessible controls, layouts and translations. | Exercise real actions and pixels separately. Check compact and scaled windows, pseudo-locales, RTL text and plurals. Require a nonempty workflow suite. |
| A18–20 | Packaging and release tools own extraction, startup, checks, metadata, source and notices. The player owns privacy and explicit diagnostic export. | Exercise the extracted products on both systems. Check the actual UI and guest backend, engine and device scope. Verify clean builds, corresponding source, release inputs, independent review, selected CI and integrated main separately. |

## Delivery boundary

A request reserves work. Read the resulting phase, pending operation,
identity and typed outcome before declaring completion. The UI receives
owned observations, immutable archive choices, menu commands and either
an unchanged frame, a clear, or an owned replacement. Retiring a session
or timeline retires the corresponding presentation. The event thread
coalesces worker notifications and services devices independently of guest
time. The worker must finish and join even if the event loop discards a
queued callback. A parent window must outlive each outstanding native dialog.
