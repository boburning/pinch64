# Pinch64 player

This is a preview or test build. Keep it separate from an existing
installation, and back up your profile before trying another version.
Compatibility, speed and sound depend on the game and computer.

## Start

1. Extract the whole archive into a new folder. On Windows, right-click it
   and choose **Extract All**. On Linux, use `tar -xzf` so links and execute
   permissions survive. Keep all the files together.
2. Install your GPU vendor's graphics driver with Vulkan. On Linux, also
   install the system Vulkan loader and use an X11 or XWayland desktop with
   OpenGL and the XCB libraries. See [startup help](#if-home-does-not-open)
   for missing files.
3. Start the player.
   - **Windows:** double-click `pinch64.exe` in the extracted folder, not
     inside the zip window. Previews are not code-signed. If Windows
     SmartScreen says it protected your PC, choose **More info**, then
     **Run anyway**. Smart App Control, where it is on, can block unsigned
     apps without that choice.
   - **Linux:** open a terminal in the extracted folder and run `./bin/pinch64`.

The player keeps saves and settings in your normal application data folder.
If you started an earlier preview with `--profile`, your saves are in that
folder, and a plain double-click will not show them. Keep starting the player
from a terminal with the same `--profile` path, as below. To try a preview without touching your progress,
start it with a separate, writable profile folder and keep using that path:

Windows PowerShell, in the extracted folder

```powershell
.\pinch64.exe --profile "$HOME\Pinch64 test"
```

Linux

```sh
./bin/pinch64 --profile "$HOME/Pinch64 test"
```

To check a download first, compare the archive's SHA-256 with the release's
`SHA256SUMS`. A window opening alone does not establish that the game
renderer works.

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

The player includes the Microsoft Visual C++ runtime DLLs it needs, such as
`vcruntime140.dll` and `msvcp140.dll`, beside `pinch64.exe`. If Windows
reports one of them or a Qt DLL missing, the archive was not fully extracted:
extract the complete archive again into a new folder. Never download
individual DLLs.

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
- **Windows.** Qt's DLLs sit beside `pinch64.exe` at the top of the package,
  which Windows searches first. `qt.conf` there points Qt at `plugins/` and
  `qml/`. Replace `Qt6Core.dll` and the others in place.

A replacement must be a Qt 6.12.1 build with the same modules, such as a
modified build of the published sources, because the player's compiled QML
uses Qt private API. To build the player against a different Qt,
use the source archive of the same release and its Qt player build guide,
`frontend/qt/README.md`.
