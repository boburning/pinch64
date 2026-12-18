# Pinch64 player

This is a preview or test build. Keep it separate from an existing
installation, and back up your profile before trying another version.
Compatibility, speed and sound depend on the game and computer.

## Start with a fresh profile

1. Check the archive's SHA-256 against the digest from your trusted source.
   Extract the entire archive into a new directory. Leave the libraries,
   plugins and QML files with the player. On Linux, use `tar -xzf` so links
   and execute permissions survive.
2. Install your GPU vendor's Vulkan driver and the system Vulkan loader.
   On Linux, use an X11 or XWayland desktop with OpenGL and the XCB
   libraries. See [startup help](#if-home-does-not-open) for missing files.
   A window opening alone does not establish that the game renderer works.
3. Open a terminal in the extracted directory and run the command for your
   system. Pick a **new, writable** profile path outside the installation.
   Keep that path for your next launch.

Windows PowerShell

```powershell
.\bin\pinch64.exe --profile "$HOME\Pinch64 test"
```

Linux

```sh
./bin/pinch64 --profile "$HOME/Pinch64 test"
```

Omitting `--profile` uses the normal application data directory, which may
already contain your progress.

## Play and return

Choose **Open game** or drop one of your own local cartridge images or ZIP
files on Home. Supported images include .z64, .v64 and .n64. Use a standard
ZIP with Store or Deflate. For multiple entries, use the arrow keys and
Enter. If names repeat, check the row number and the displayed revision
and digest. Escape cancels selection.

Controller 1 starts with the keyboard. Arrows move the stick. X, C, Z and
Enter press A, B, Z and Start. Press Escape to pause and check controls.
Use **Game setup** on Home for memory and accessories. Use **Open paused**
to inspect the mounted cards before letting the game run.

Save in the game. Wait for writes to finish, close normally, then reopen the
same game with the same profile. A temporary state lasts only for the current
session. A ZIP entry and its equivalent raw image use the same cartridge save.

## Keep progress safe

Close the player and copy the entire profile before trying another version.
Keep the old player and that backup. For an upgrade check, point the new
player at a separate copy. Keep `saves`, `paks`, settings and history together.
A shared Controller Pak can hold saves for several games.

If a write fails, pause, check the message and use **Copy saves…** to a
different writable location before discarding anything. Check free space and
close any other window using the same profile. Keep both copies if they
differ. A forced exit can lose pending writes.

For a report, use the commit and platform from `MANIFEST.json`. Include
the action, symptom and any visible error. Review reports for personal paths.
Keep games, saves and private logs local.

## If Home does not open

### Windows x64

If Windows reports a missing `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll` or
`MSVCP140.dll`, the player needs the Microsoft Visual C++ x64 Redistributable.
Look for `bin/vc_redist.x64.exe` in `MANIFEST.json`. If included, open
the installer's **Properties → Digital Signatures** and check
for a valid Microsoft signature. With permission to change this PC, run
the installer and retry the same launch command.
If the installer is missing or you cannot verify it, ask your administrator
for the runtime. Never download individual DLLs.

For a missing Qt DLL, extract the complete archive again into a new folder.

### Linux

Run from a terminal in your graphical desktop. If you see
`could not connect to display`, check that X11 or XWayland is running
and accessible from that terminal. The `xcb-cursor` message can appear
for other failures too.

For a missing library or an XCB plugin that was found but could not load,
check **both** files from the root of a trusted, verified extraction.

```sh
ldd ./bin/pinch64 ./plugins/platforms/libqxcb.so
```

Look for `not found`. For a missing Qt library or plugin, extract the
archive again with `tar -xzf`. For a missing system library, use your
distribution's package manager. Here are examples for Debian 13.

| Missing file | Package |
| --- | --- |
| `libOpenGL.so.0` | `libopengl0` |
| `libxcb-cursor.so.0` | `libxcb-cursor0` |
| `libxcb-icccm.so.4` | `libxcb-icccm4` |
| `libxkbcommon-x11.so.0` | `libxkbcommon-x11-0` |

Retry the same launch command. If GLX or OpenGL fails to initialize,
check the desktop's OpenGL driver. A clean `ldd` result cannot confirm
a working driver.

## Replace the Qt libraries

The player loads Qt as ordinary shared libraries and plugins, so you can
use your own Qt build in their place. `MANIFEST.json` lists the deployed
files. The release notes link to the release that offers the unmodified Qt
and ICU sources.

- **Linux.** The player finds Qt through its RUNPATH
  (`$ORIGIN:$ORIGIN/../lib`), so `bin/` is searched before `lib/`;
  `LD_LIBRARY_PATH` takes precedence over both.
  `bin/qt.conf` points Qt at the package root, so plugins load from
  `plugins/` and QML modules from `qml/`. Replace a library such as
  `lib/libQt6Core.so.6.12.1`, keeping its `.so.6` link, or the matching
  plugin or QML module.
- **Windows.** Qt's DLLs sit beside `bin/pinch64.exe`, which Windows searches
  first. `bin/qt.conf` likewise points Qt at `plugins/` and `qml/` in the
  package root. Replace `bin/Qt6Core.dll` and the others in place.

A replacement must be a Qt 6.12.1 build with the same modules, such as a
modified build of the published sources, because the player's compiled QML
uses Qt private API. To build the player against a different Qt,
use the source archive of the same release and its Qt player build guide,
`frontend/qt/README.md`.
