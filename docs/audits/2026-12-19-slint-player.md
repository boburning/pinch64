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

At the cutover the player shipped the reference CPU and native RSP.
Native CPU tests were separate. See [D34](../DECISIONS.md#d34-delivery-boundaries)
for current defaults. Headless, SDL diagnostic, libretro, core and standalone
application claims keep their own scope.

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

## How to read the results

Each link identifies the change or the run that tested the behavior. Results
apply to the named revision and configuration. Use the
[integration PR](https://github.com/boburning/pinch64/pull/1577) to check
which results were repeated together. A service test can isolate a failure
that a picture of a menu would miss. A service test alone cannot show that
someone can reach the action, read the warning and get back to the game.

### What the build includes

* **A01–02.** The [dependency record](../DEPENDENCIES.md#standalone-player)
  covers version and license choices. The UI project selects edition 1.19,
  Fluent styling and embedded resources. Cargo locks the runtime, compiler
  and test backend to 1.19.1. On the Linux and Windows x86-64 targets,
  adding test edges to the desktop graph added the Slint test backend.
  Core, headless, libretro and the player service could all be selected
  without Slint, including build and test edges. A cross-target Cargo
  query checks selection. Use native runs to check the binaries.
* **A03.** Use the [desktop guide](../../crates/pinch64-slint/README.md)
  and [player checks](https://github.com/boburning/pinch64/pull/1658#issuecomment-7878186790)
  to distinguish the shipping configuration from a native CPU build.
  [Two builds](https://github.com/boburning/pinch64/pull/1577#issuecomment-7879319806)
  reported native RSP. The opt-in CPU retired both native and reference
  instructions. A cold restart in each direction advanced a shared SRAM
  counter at boot and on a new B press. The two cartridge variants used
  the same authored program.

### Starting, playing and returning

* **A04.** The [Linux lookup and cold reopen](https://github.com/boburning/pinch64/pull/1577#issuecomment-7877700011)
  and [Windows profile checks](https://github.com/boburning/pinch64/pull/1577#issuecomment-7878224495)
  used disposable data. Keep the known-folder comparison separate from
  opening a profile and testing writes.
* **A05–06.** The [first X11 run](https://github.com/boburning/pinch64/issues/370#issuecomment-7857819108)
  checked saved bytes and a new action after reopening.
  [Archive selection](https://github.com/boburning/pinch64/pull/1638#issuecomment-7872812935)
  covered long names and selection on both hosts. The
  [window checks](https://github.com/boburning/pinch64/pull/1577#issuecomment-7878411385)
  include drag and drop, starting paused and normal versus buffered saves.
* **A07–09.** [Keyboard remapping](https://github.com/boburning/pinch64/pull/1594#issuecomment-7863199984),
  [release ordering](https://github.com/boburning/pinch64/pull/1634#issuecomment-7871215651)
  and the Windows profile checks cover keypad and row keys.
  [Assignment, calibration and reconnect](https://github.com/boburning/pinch64/pull/1589#issuecomment-7862722549)
  and [guest motor commands](https://github.com/boburning/pinch64/pull/1577#issuecomment-7878913592)
  used virtual gamepads. With solo pause enabled, losing controller 1
  paused the game. The keyboard resumed it with that controller absent.
  Losing a controller during four-player play left the game running.
  The callback log cannot establish physical vibration.

### Protecting progress and closing

* **A10–11.** The [live checks](https://github.com/boburning/pinch64/pull/1577#issuecomment-7878411385)
  include save history, state changes, recovery, copies and all three export
  layouts. [Clock and save failures](https://github.com/boburning/pinch64/pull/1645#issuecomment-7875196911)
  preserved external changes during refused replacements.
  An [independent service caller](https://github.com/boburning/pinch64/issues/370#issuecomment-7879227674)
  checked readiness, input gating and competing writes without a window.
  The [service test](https://github.com/boburning/pinch64/pull/1663#issuecomment-7879618011)
  checks exact names, case, all saved bytes and the mapping from ports to
  cards. The window run separately checks the folder chooser.
* **A15.** [Closing during EEPROM programming](https://github.com/boburning/pinch64/pull/1577#issuecomment-7877838920)
  exercised a write that could finish only after resuming. Check the
  [worker and close changes](https://github.com/boburning/pinch64/pull/1578#issuecomment-7859696079)
  for cancellation and shutdown behavior.

### What the player sees and hears

* **A12–13.** [Startup sampling](https://github.com/boburning/pinch64/pull/1650#issuecomment-7876547591)
  compared first pictures with the same workload. The
  [Windows handoff trace](https://github.com/boburning/pinch64/pull/1577#issuecomment-7877824314)
  found a missed sample on a cold launch. Keep the worker event,
  submission of a frame and observation of a pixel separate.
  The [Windows checks](https://github.com/boburning/pinch64/pull/1578#issuecomment-7858782995)
  also covered software UI rendering, a missing guest Vulkan driver,
  fullscreen, resizing and restoring the window.
* **A14.** A [disk output](https://github.com/boburning/pinch64/pull/1577#issuecomment-7878740102)
  recovered during pause. Guest ticks stayed fixed and stereo samples
  returned after Resume. The debug runs had short pulls.
  The [Windows process meter](https://github.com/boburning/pinch64/pull/1578#issuecomment-7858782995)
  measured activity with a separate tone. Neither establishes audible
  continuity. The [timing comparison](https://github.com/boburning/pinch64/pull/1577#issuecomment-7859738661)
  used dummy audio.
* **A16–17.** [Contrast and focus](https://github.com/boburning/pinch64/pull/1630#issuecomment-7870749365),
  [text and layouts](https://github.com/boburning/pinch64/pull/1636#issuecomment-7871830955)
  and [large Diagnostics controls](https://github.com/boburning/pinch64/pull/1649#issuecomment-7875659661)
  combine control assertions, rendered pixels and window tests.
  Linux window results here cover X11. Native Wayland, assistive technology
  usability and full translations need separate evidence.

### Packaging and delivery

* **A18.** Check both extracted Linux formats and the Windows archive.
  [Native desktop runs](https://github.com/boburning/pinch64/pull/1578#issuecomment-7858782995)
  and a successful CI install cover different operations. Check the
  picker and the input and renderer paths on the extracted binaries.
* **A19.** The [packaging work](https://github.com/boburning/pinch64/pull/1602)
  covers the AppImage, corresponding source and preview assembly.
  The [contributor checks](https://github.com/boburning/pinch64/pull/1661)
  cover the site generator, skill discovery and historical QML references.
  Keep [earlier source obligations](../DEPENDENCIES.md#standalone-player)
  accessible after the change.
* **A20.** Check the [integration record](https://github.com/boburning/pinch64/pull/1577)
  for removal of the Qt application, the independent review, the combined
  checks and the actual result on main. A test merge on the integration
  branch cannot establish any subsequent release.
