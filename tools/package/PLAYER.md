# Pinch64 player candidate

This is a local test build. Keep it separate from an existing installation.
Compatibility, speed and sound depend on the game and computer.

## Start with a fresh profile

1. Extract the entire archive into a new directory. Leave the libraries,
   plugins and QML files with the player. On Linux, use `tar -xzf` so links
   and execute permissions survive.
2. Install your GPU vendor's Vulkan driver and the system Vulkan loader.
   Linux also needs an X11 or XWayland session and Qt's XCB dependencies.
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
