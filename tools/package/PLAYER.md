# Pinch64 player

This preview runs local games offline. Compatibility, speed and sound vary
by game and computer. You need your own game files. Pinch64 needs no BIOS.

**Already used an older version?** Close it, back up your profile and read
[Coming from an older version](#coming-from-an-older-version) first.

## Quick start

1. **Get it ready.**
   - **Windows:** choose **Extract All** on the downloaded ZIP, into a new folder.
     Keep the extracted files together and double-click `pinch64.exe`.
     Windows may [warn you about it](#if-windows-warns-you) first.
   - **Linux AppImage:** allow the file to run as a program, usually in its
     properties in the file manager, and double-click it.
   - **Linux tar archive:** extract it into a new folder and run `./bin/pinch64`
     in a terminal there.
2. **Open a game.** Choose **Open game** and pick a `.z64`, `.n64` or `.v64`
   file, or a ZIP or 7z file that holds one. To see all your games in a list,
   choose **Games folder…**.
3. **Play.** The arrow keys move the stick. X is A, C is B, Z is Z and Enter is
   Start. A connected gamepad works too. **Controls…** on Home shows your
   keys and the usual gamepad buttons. You can
   [change both](#change-the-controls).
4. **Pause** with Escape, or Back on the gamepad. The menu has **Resume**,
   **End game** and the settings.
5. **Save inside the game**, as on the console. Pinch64 keeps that save for the
   next time you open the game.

If something doesn't start, see [what you need](#what-you-need) and
[If the player won't start](#if-the-player-wont-start).
[Known limits](#known-limits) lists what isn't right yet or isn't tested enough.

## Coming from an older version

Save in the game before you update. This version can't load save states
or Continue points from Preview 25 or earlier. To watch a Preview 25 movie,
use Preview 25. [Keep progress safe](#keep-progress-safe) has the details.

Your saves and settings are in a folder called the profile. Close the player
and back up that whole folder before you start another version, and keep your
old player.

- **You started with `--profile`:** earlier guides used
  `--profile "$HOME/Pinch64 test"` for the first run. Your saves are in that
  folder, `Pinch64 test` in your home folder. Pass the same `--profile` to go
  on with them. A double-click doesn't show them.
- **You started without it:** the profile is `%LOCALAPPDATA%\Pinch64` on Windows
  and `$XDG_DATA_HOME/Pinch64` on Linux, by default `~/.local/share/Pinch64`. A
  double-click uses it again, and playing can update it.
- **You use [portable mode](#keep-everything-in-one-folder):** follow the
  update steps there.

To try the new version without touching any of these, start it with a profile
folder that doesn't exist yet. It begins without your saves. Run the command for your download from its folder. You
can append the path to a game in quotes to launch it directly.

**Windows PowerShell**

```powershell
.\pinch64.exe --profile "$HOME\Pinch64 trial"
```

**Linux AppImage**

In the folder containing the AppImage, replace `YOUR-DOWNLOADED-FILENAME.AppImage`
with the exact name of the file you downloaded. If mounting fails, use the
tar archive with the same profile.

```sh
appimage="./YOUR-DOWNLOADED-FILENAME.AppImage"
chmod +x "$appimage" &&
    "$appimage" --profile "$HOME/Pinch64 trial"
```

**Linux tar archive**

```sh
./bin/pinch64 --profile "$HOME/Pinch64 trial"
```

Keep using the same profile path to see the same progress.

## What you need

You need a 64-bit (x64) computer and a graphics driver with Vulkan support.
On Linux use a system with glibc 2.38 or newer, such as Ubuntu 24.04, Debian 13
or Fedora 39. On an older one the player ends at once, and only a terminal shows
a message about `GLIBC_2.38`. Use X11 or XWayland and a working desktop file
portal for the game picker. A desktop system usually has the other libraries.
On a small one, install these and your graphics card's Vulkan driver:

- Debian and Ubuntu: `libvulkan1 fontconfig fonts-dejavu-core libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon-x11-0`
- Fedora: `vulkan-loader fontconfig dejavu-sans-fonts libX11 libX11-xcb libXcursor libXi libxkbcommon-x11`

Mesa's drivers for AMD, Intel and others are in `mesa-vulkan-drivers`.

To check a download, compare its SHA-256 with `SHA256SUMS` from the release.
Source archives and debug symbols are separate downloads for developers and
are not needed to play.

The AppImage needs host FUSE support and `fusermount3`. If those are unavailable,
choose the Linux tar archive; it contains the same player. Extract it with
`tar -xzf` into a new folder and keep the files together.

## Keep everything in one folder

In portable mode Pinch64 keeps its profile beside the application, so you can
move both together. Put the application in a folder of its own and create an
empty file named `pinch64-portable.txt` there: beside `pinch64.exe`, beside the
AppImage, or beside the `bin` folder of the Linux archive. If Windows hides file
extensions, check that the name isn't `pinch64-portable.txt.txt`. Then start
Pinch64 without `--profile`. Saves and settings go into `Pinch64-profile` in
that folder. **Game setup…** shows which profile is in use.

A profile you already have stays where it is, and portable mode starts without
its saves. To go on with them, close Pinch64 and copy that whole profile folder
beside the application under the name `Pinch64-profile` before the first start.
From then on the two don't share progress.

Close Pinch64 before you move the folder or copy it as a backup. Games, patches
and cheat files inside it move along. Files outside it have to stay where they
are. Deleting the folder deletes your saves too.

On Windows with Preview 16, we ran an ordinary copy and a portable copy
side by side. Each kept its own saves. When we closed either window, the
keyboard worked in the other. A game we had paused stayed paused.

If you use Preview 15, pause before switching windows. If the keyboard
stops controlling the game when you return, press Escape to pause, then
Escape again to resume.

Moving was tested on one computer, including to another Windows drive.
Moving between computers or between Windows and Linux is untested.
We haven't tested on a Windows computer without developer tools.

To update, save in the game first, because a save state may not load in another
version, or not play on correctly. Then close Pinch64 and copy the whole folder
as a backup. Extract the new version to a new folder, or put the new AppImage
in one. Before you start it, move `Pinch64-profile`, `pinch64-portable.txt` and
your games, patches and cheat files to the same places in it. To go back, make
another backup and do the same with a newly extracted old version.

If you go back, an old version can say that some settings couldn't be read and
show no recent games. Your saves aren't affected, and the list is there again
in the new version.

## Play and return

Choose **Open game** on Home. On Windows and X11 (including XWayland),
you can also drop one local cartridge image, ZIP or 7z file if the file
manager allows Copy. Native Wayland windows do not support file drops.
Supported images include .z64, .v64 and .n64. Use a standard ZIP with Store
or Deflate, or a 7z file with LZMA2, LZMA or Copy, without a password. If it
contains several games, choose the entry you want. Check
its row, revision and digest if names repeat. Escape cancels the choice.

To cancel a normal launch, press Escape or choose **Cancel** on the
**Opening game…** screen. Check that Home returns. Play can start
before the screen changes, so Escape may pause the game instead.
Choose **End game** from the pause menu to stop. This won't undo
changes to the cartridge save or a shared Controller Pak.

To check a game before it runs, choose **Game setup…** on Home, then
use **Open paused…** to select the file. A cancelled load or archive
choice here takes you back to Game setup. To leave without playing, wait
for **Paused** and choose **End game**. Pressing Escape at the pause
menu can start play.

Save in the game, wait for writes to finish and close normally. Reopen
the same game with the same profile. An archive entry and its equivalent raw
image share cartridge saves.

On Home, open **Settings…** and switch **Appearance** from **System**
to **True black** for black menus and borders around the game. You can
use it on any display, including OLED screens. The game picture stays
the same. Switch back to **System** to follow your desktop. Pinch64
remembers your choice for this profile. High contrast takes priority.

For finer edges on 3D shapes, pause and choose **Picture…**. Set **Picture
settings** to **This game** if other games should stay as they are, and **Game
resolution** to **Double**. Resume and save in the game, then pause, choose
**End game** and open the game again. Text and pictures that a game draws from
small images stay as they are. Double needs more from the graphics card, so go
back to **Original** if the game slows down. Online games always use the
original resolution.

**Soften flashing** is off by default. On Home, choose **Settings…** and
**Picture** before opening a game, or use the picture settings in the pause
menu. A game with its own picture settings keeps its choices. This option
reduces some fast, large flashes, but the first flashes, small flashes and
alternating patterns can remain. This is not medical protection. Do not rely
on this option if flashing can harm you.

## Change the controls

You can change the controls on Home, before you open a game. Changes to keys
and buttons are saved at once.

- **Keys:** choose **Controls…**, then **Change keys…**. Choose a control and
  press the new key. **Left-hand keys** and **Right-hand keys** put the whole
  game within reach of one hand.
- **Gamepad buttons:** choose **Gamepads…**, then **Controller 1 controls**.
  Choose an N64 button, then pick the gamepad button for it from the list.
- **A stick that drifts:** on the same page, raise **Left stick dead zone**.
- **A gamepad on the wrong controller:** in **Gamepads…** tilt its left stick to
  see which one it is. Select it, for example with **Select gamepad 2**, and
  choose where it goes. Pinch64 remembers which of two different gamepads comes
  first.

While a game is paused, **Keyboard…** and **Gamepads…** in the menu do the same.
There you can also give one game its own gamepad buttons.

If a gamepad does nothing, open **Gamepads…** on Home:

- **It isn't listed:** Pinch64 hasn't found it. Connect it again, and check that
  your computer sees it.
- **The page says that Pinch64 doesn't know its buttons:** if the gamepad has a
  mode switch or button, such as X and D, try the other position. Otherwise
  choose **Set up** and its name. Each time, press the button that Pinch64 asks
  for, or choose **Skip this one** if the gamepad has none. Pinch64 remembers
  them for the next time you connect it.
- **It is listed:** tilt its left stick to see which entry it is. A game for one
  player uses controller 1. If yours is on another one, select it and move it to
  controller 1, or swap it with the gamepad there.

## Keep progress safe

To try an upgrade with existing progress, close the player and work with
a separate copy of the whole profile. Keep `saves`, `paks`, settings and
history together. A shared Controller Pak may hold saves for several games.

Save in the game before you upgrade. **This version can't load save states
or Continue points from Preview 25 or earlier.** The layout of the saved
console state has changed.
Keep the old version's executable and a full copy of its stopped profile if you
rely on those states or movies. Ordinary in-game saves are separate.

If any recent game remembers a Transfer Pak, even an empty one, Preview 25
can't read the recent games list. Open the game file directly or return to
the newer player to use that list. Keep the profile folder intact.

Versions can load states from other builds with the same layout, but
there is no promise that every state will load. If the new version refuses an
old state or stops offering **Continue where you left off**, use the game's
own saves to pick up where you last saved.

**Quick save** (F2 by default) replaces an unprotected state without asking,
even if it couldn't load. To keep a state, pause and choose **Protect this
state** in **Game progress…**. Quick save leaves a protected state alone.
Choose **State slot** to cycle through the five slots. Use **Save state** in
an **Empty** slot. If all five are full, save in the game until you're ready
to replace a state.

If saving needs attention, pause and keep the game open. Forcing it to
exit can lose pending writes. If the pause menu says **Check saves**,
choose **Review save problem…** to see which files need attention. If
another window is using the profile, close it normally. Keep both copies
if the data differs.

If the profile drive is full, choose **Back**. To keep a separate copy
on another drive, open **Game progress…** and choose **Copy saves…** if
offered. Check that the copy succeeded. The copy includes only completed
writes to the N64 cartridge and installed Controller Paks. A game can save
in several parts, so even a successful copy can hold an incomplete save.
Game Boy saves and cartridge clocks are excluded. Your profile stays
unchanged.

Free space on the profile drive without moving or renaming profile files.
If the game was saving or you're unsure, choose **Resume** if available,
let the game finish and pause again. Do this even if **Retry save and end**
is already offered. Confirming **End session…** during a cartridge write
loses that unfinished write. During solo play, Pinch64 retries automatically.
If the save problem remains after the game finishes saving, choose
**Retry save and end**.

**Open N64 files with Pinch64** on Home adds it to your file manager for .z64,
.n64 and .v64 files. Another application that opens them now stays the default,
unless you chose Pinch64 yourself. On KDE, check that. On Windows, choose Pinch64
under **Open with** as the app to always use if you want a double-click to open
it. Pinch64 may be further down that list. The games open with the profile you use at
that moment. Choose the same button again to take it back, also before you delete
Pinch64. After an upgrade or after you move Pinch64, choose it again there. Until
then the entry looks for the old copy.

To see whether a newer version is out, choose **Check for updates** on Home.
Only then does Pinch64 ask GitHub. It can open the page of the newer release
in your browser, and downloads or installs nothing itself.

## If Windows warns you

Windows may say **Windows protected your PC** when you first start a version.
Pinch64 previews aren't signed, so Windows doesn't know who made them, and it
warns about new downloads that few people have started yet. The warning by
itself doesn't mean that something is wrong with the file, or that it is safe.
Choose **Don't run** for now and check the download first.

1. Make sure the ZIP came from the
   [Pinch64 release page](https://github.com/boburning/pinch64/releases). If it
   didn't, don't use it. Download the ZIP there.
2. In File Explorer open the folder with the ZIP, click the address bar, type
   `powershell` and press Enter. In the window that opens, run
   `Get-FileHash .\Pinch64-[0-9]*-Windows-x64*.zip | Format-List`.
3. Download `SHA256SUMS` from the same release and open it in Notepad. The
   **Hash** must match the line for your ZIP. Capital letters make no
   difference, and neither does a ` (1)` that your browser added to the name. If
   it doesn't match, don't use that ZIP. Download it again. If it still doesn't
   match, don't run it.
4. If it matches, you have the file from the release page. Extract that ZIP into
   a new folder. If you use portable mode, move your own files there now, as
   described under [Keep everything in one folder](#keep-everything-in-one-folder).
5. Start `pinch64.exe` in the new folder and choose **More info**, then
   **Run anyway**. That allows this one file. A new version can warn again.

The match doesn't prove that a program is safe. It shows that the file is the
one Pinch64 published, so go on only if you trust the project.

Leave Windows' protection on. If **More info** shows no **Run anyway**, or
Windows says that Smart App Control or your organization blocked Pinch64, this
preview can't run on that computer. If Windows names a virus or another threat,
don't run the file, and [report it privately](https://github.com/boburning/pinch64/security/policy).

## Known limits

Most of these problems were found before games ran in a new way, described below.
It should help with the slow ones, but they haven't all been checked again. If you
still notice one of them, a report helps:

- **Short gaps in the sound before play begins,** for example while a game or a
  course loads. In tests on the PC described below, Super Mario 64, Mario Kart 64
  and Ocarina of Time each lost up to about 0.12 seconds in total.
- **Some games are less smooth in places than in Preview 17.** Examples are the
  entrance to the village in Banjo-Tooie and the crowded start in F-Zero X. They
  show fewer new pictures, and some games may also run slower there. Pinch64's
  drawing time now follows more of the published measurements of a real N64, but
  none of them covers these scenes. The file screen of Ocarina of Time also
  shows about half as many new pictures as before, but there recordings of a
  real N64 show the same.
- **Nintama Rantarou 64 Game Gallery:** the picture can freeze soon after you
  start a game in it, while the sound goes on.
- **Linux systems that forbid programs to create code in memory:** with Mesa's
  software Vulkan driver, the player can close when a game opens.

These things haven't been tested enough yet, so
[reports help](https://github.com/boburning/pinch64/issues/new?template=bug_report.yml).
The end of this guide says what to include.

- **The new way games run.** This version runs games in a new, much faster way.
  It has been tried in far fewer games than the old one. If a game stops,
  freezes or acts oddly, please report it, also if it worked before.
- **Other computers.** Super Mario 64, Mario Kart 64 and Ocarina of Time ran at
  full speed in short tests on one Windows PC, with a Ryzen 7 5700X and a Radeon
  RX 9070 XT, and on a Steam Deck. A slower processor may not keep up, and more
  demanding games can still be too slow on a Steam Deck. Graphics cards from
  other makers, and speed on a Linux desktop, aren't tested.
- **Later parts of games.** Most games are only tried in their menus and early
  play.
- **Real gamepads and vibration.** The tests use simulated gamepads.
- **Playing over a network.** The tests use one computer or a simulated
  network, not two real computers. Online games use the same engine as solo
  play. A slow computer or connection can hold up everyone in the room.

## If the player won't start

- On Windows, extract the whole ZIP again if a runtime file such as
  `vcruntime140.dll` or `msvcp140.dll` is missing. Never download individual
  DLLs.
- Pinch64 says why it can't start, in a window on Windows and in a desktop
  notification on Linux. If a Linux desktop shows nothing, start the player in
  a terminal there. It is the only place that shows a missing Fontconfig or a
  glibc that is too old, because Pinch64 doesn't run at all then.
- If a library is missing, install it from the list above. If the picker is
  unavailable, check the session's desktop portal and its file chooser or pass
  a game on the command line.
- If Pinch64 finds no working graphics driver, or says that a game runs slowly
  because your graphics card isn't in use, install or update the card's driver
  from its maker. On Linux install the Vulkan loader and driver from the
  [list above](#what-you-need).

For display trouble, close the player and try a software-rendered interface
in a new terminal. The game renderer still needs Vulkan. On Linux run
`SLINT_BACKEND=winit-software ./bin/pinch64`.
For the AppImage, replace `./bin/pinch64` with `./` followed by the
downloaded filename. On Windows use a new PowerShell window and run

```powershell
$env:SLINT_BACKEND = "winit-software"
.\pinch64.exe
```

If you start Pinch64 with `--profile`, add it and its path here too. Close the
terminal to return to normal startup.

If you report a problem, include the action, symptom and any visible
error. Include the commit and target from `MANIFEST.json` for an extracted
archive. For the Linux x64 AppImage, include the commit from the release
notes and mention the AppImage. Remove personal paths. Keep games, saves
and private logs local.
