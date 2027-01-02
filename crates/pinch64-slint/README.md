# Pinch64 desktop player

Pinch64 plays local cartridge images on Windows and Linux. You can use a
keyboard or gamepads, keep a separate profile for testing, and return to the
same in-game progress after closing the window. Play works offline.

For a download, follow **PLAYER.md** in the package. The
[package guide](../../tools/package/PLAYER.md) covers extraction, starting
with an isolated profile and display troubleshooting.

## Build from source

Use the
[desktop prerequisites and platform instructions](../../tools/package/README.md#build-the-desktop-player).
You need the renderer submodule, the pinned Rust toolchain and a C/C++ build
environment. Use an x64 developer prompt on Windows. On Linux use an X11
desktop or XWayland with a working desktop file portal. The game needs Vulkan
even when you select the software interface.

From the repository root, run

```sh
git submodule update --init third_party/parallel-rdp-standalone
cargo build --locked --release -p pinch64-slint --no-default-features --features player --bin pinch64
```

The headless diagnostic also builds an executable called `pinch64`. Select
the package explicitly and use a separate build directory if you keep both.
To try the desktop build with a new profile, pick a folder you can write to.
These examples assume Cargo's default output location.

**Windows PowerShell**

```powershell
.\target\release\pinch64.exe --profile "$HOME\Pinch64 trial"
```

**Linux**

```sh
./target/release/pinch64 --profile "$HOME/Pinch64 trial"
```

Keep using the same profile path to see the same saves. The default profile
is `%LOCALAPPDATA%\Pinch64` on Windows and `$XDG_DATA_HOME/Pinch64` on Linux,
usually `~/.local/share/Pinch64`. Opening a game can update that profile.
For an upgrade test, close the player, back up the whole profile and point
`--profile` at a **separate working copy**. Keep saves, cards, history and
settings together.

**Game setup…** on Home shows which profile is in use, and **Open profile
folder** shows it in the file manager.

### Try a profile beside the application

This is [optional portable mode](../../docs/IMPLEMENTATION_PLAN.md#optional-portable-mode).
On the published packages, moving a copy and adopting a profile
([Windows](https://github.com/boburning/pinch64/issues/41#issuecomment-8041258350),
[Linux](https://github.com/boburning/pinch64/issues/41#issuecomment-8044189796))
and updating from Preview 14 to 15 and back
([Windows](https://github.com/boburning/pinch64/issues/41#issuecomment-8073901049),
[Linux](https://github.com/boburning/pinch64/issues/41#issuecomment-8071443141))
worked.

On [Windows Preview 16](https://github.com/boburning/pinch64/issues/41#issuecomment-8104192951)
an ordinary copy and a portable copy kept separate saves and Controller Paks
while both were open. In both launch orders, the game that resumed when the
other window closed responded to the first fresh key. A game paused by
the player stayed paused. On
[Preview 15](https://github.com/boburning/pinch64/issues/41#issuecomment-8087213524),
pause before switching windows. If the keyboard stops controlling the game
on return, press Escape to pause and Escape again to resume.

On a [full Windows memory drive](https://github.com/boburning/pinch64/issues/41#issuecomment-8092753205),
the portable copy kept the previous saves and let us copy the latest
progress to another drive. After we freed space, both automatic retry
and **Retry save and end** saved the new progress. We haven't tested
on a Windows computer without developer tools or moved a profile
between computers.

Start the player with `--portable`, or put a file named `pinch64-portable.txt`
beside the application to do the same at every start. What is in the file does
not matter. If Windows hides file extensions, look that the name isn't
`pinch64-portable.txt.txt`. The profile is then the folder `Pinch64-profile` in the same place:

- in the folder of `pinch64.exe` on Windows
- in the folder of the AppImage itself
- at the top of an extracted Linux archive, beside its `bin` folder

`--profile` comes first if you give both. Pinch64 copies nothing from another
profile. If it can't write there, it says so on Home and uses no other profile.
Deleting the application's whole folder also deletes this profile.

You can move or rename the application's folder while Pinch64 is closed. Games,
patches, cheat files and a games folder inside it move along, and Pinch64 still
finds them. It remembers anything outside by its full path, so that has to stay
where it is. The profile's folder has to keep its name and stay in that folder:
a copy of the profile alone finds none of the files beside the original.

To go on with an existing profile, look up its folder in **Game setup…** before
you add the file above, and close Pinch64. Copy that whole folder beside the
application under the name `Pinch64-profile`. If there is one already, rename
that first to keep it. The original stays as it is, and the two don't share
progress from then on. Start the portable copy once before you move it. If the
old profile knew a file or the games folder below the application's folder
through a link, choose it again after the move.

Everything below the application's folder counts as part of it. If an AppImage
is in a folder with other things, such as Downloads, move it to a folder of its
own before you use this mode. Otherwise Pinch64 looks for games from Downloads beside the AppImage
once you move it.

To update, close Pinch64 and copy the application's whole folder as a backup.
Extract the new version to a new folder, or put the new AppImage in one, and
start it from there once you have moved `Pinch64-profile`,
`pinch64-portable.txt` and your own files to the same places in it. To go back,
make another backup and do the same with a newly extracted old version: an older
one may keep fewer earlier versions of your saves. Saves and settings stay, but
a save state [may not load](#states-from-another-version) in another version. If the old version doesn't accept
something from the new one, use the backup, which has the progress from before
the update.

To back up, copy the application's whole folder while Pinch64 is closed. To
remove only the application, delete everything but `Pinch64-profile` and your
own files.

Resize or maximize the window, then close normally to keep that choice
in the profile. Closing while minimized or in fullscreen keeps the last
windowed size and maximized state. Pinch64 fits the size to the current
display and leaves positioning to the desktop.

## Desktop artwork

The [v3.1 artwork](../../docs/FRONTEND.md#brand-permissions) ships with the
player. To preview replacements, pass `--brand-dir` followed by the extracted
production `runtime` directory. Each available window icon, flat wordmark or
mascot overrides its bundled counterpart for that run. Missing or unreadable
files leave the defaults in place. The executable and AppImage icons stay
the same.

Primary actions such as **Open game** use coral on dark desktops and deep
red on light desktops. High contrast keeps the system highlight colors
where available and uses a square focus outline.

## Start and finish a session

1. Choose **Open game** or append the quoted game path to the launch
   command. Cartridge formats include `.z64`, `.v64` and `.n64`. On Windows
   and X11 (including XWayland), you can also drop one local file on Home.
   The file manager must allow Copy. Pinch64 leaves the file in place.
   Native Wayland windows do not support file drops. A [BPS
   patch](#play-a-game-with-a-patch) or a [cheat
   file](#play-a-game-with-cheats) works in both places: choose the game it is
   for next. The first folder that you drop on Home becomes your games
   folder. A save from another emulator isn't a game: Home says where to
   import it.
2. If a ZIP or 7z archive contains several games, use Up or Down to
   highlight one. Press Enter to open it or Escape to leave the list.
   An archive containing a single game opens directly.
3. To cancel a normal launch, press Escape or Back on the first gamepad, or
   choose **Cancel** on the **Opening game…** screen. Check that Home returns. Play can start
   before the screen changes, so Escape may pause the game instead.
   Choose **End game** from the pause menu to stop. This won't undo
   changes to the cartridge save or a shared Controller Pak.
4. Use the controls below. When your first game shows its picture, a notice
   says how to open the menu and, without a gamepad, which keys are Start and
   A. Press Escape to pause and choose **Resume** to continue. F11 or
   Alt+Enter toggles fullscreen during a session.
5. Save inside the game. Wait for any pending writes. Choose **End game**
   from the pause menu and open the game again with the same profile.

If a game stays dark with **This game can’t start**, the cartridge's own boot
code refused it: the start of the game doesn't match the checksum in its
header. A console refuses such a file too. It can be damaged, or edited by
a tool that didn't correct the checksum. End the game and try another copy.

If a game stops and Pinch64 says **Its file may be incomplete**, its size isn't
that of a cartridge, which holds whole megabytes. A download that ended early
can be the reason, so try another copy. Homebrew often has such a size and is
complete: it plays as usual, and only a stop shows the message. A patched game
never shows it, because the patch has checked it.

Some hacks and translations change that boot code itself, usually to turn the
check off. A console refuses their cartridge, because its boot chip doesn't
know the code. Pinch64 starts such a file. It can't tell a change from damage,
so it says **This game's start-up code is changed or damaged** when the game
opens, until there is a point to continue from, and when the game stops
unexpectedly. The file and its saves are handled like those of any other game.
It doesn't show in the games folder, which also can't find it again after it
moves: use **Open game**.

Some hacks set a picture height that doesn't fit the console's video register.
The console keeps only the low bits, so its fields are far too short, and
the picture can stay black. After two seconds of that, Pinch64 says once per game
**This game sets a picture height that the N64 can't show**. It doesn't change
what the game does.

To check a game before it runs, choose **Game setup…** on Home, then
use **Open paused…** to select the file. A cancelled load or archive
choice here takes you back to Game setup. To leave without playing, wait
for **Paused** and choose **End game**. Pressing Escape at the pause
menu can start play.

Home lists up to eight **Recent games**, newest first. A game joins the list
once it shows a picture, runs for ten seconds without one, or pauses sooner,
for example to show a warning. A game that its own boot code refused before
that adds nothing. An open that fails or is cancelled adds nothing, and neither
do the Game setup options to open paused, with buffered EEPROM or with an
imported save. Choose a game to open it as if you had picked its file again. An
archive with several games asks again which one to play. When two games share a
file name, the list adds the folder name. A game whose file is missing, for
example on an unplugged drive, stays listed as not found. Choose it again once
the drive is back, or choose **Forget** beside it. Home checks the files in the
background when it starts, when you return from a game and when a listed game
fails to open or is cancelled, so a network drive that does not answer holds up
neither Home nor the other games. A game counts as there until its check says
otherwise. Opening a game from a drive that does not answer still waits for the
system to give up, like any other open. The list is `recent.bin` in the
profile. It holds game, patch, cheat and Game Boy paths, cartridge identities and the SHA-256
of each game before and after any patch. Deleting it removes only the list,
never saves or settings. A list written on another operating system is ignored
and replaced by the next game.

If the window has room beside the list, Home shows the picture of the latest
game: your own, or **Where you left off**, as in the games folder below. Point
at another game, or move to it with the keyboard or a gamepad, to see its
picture. With a cheat file, that is where you left off with cheats. With a
patch, it is only where you left off in the patched game. An older entry with a
patch shows that after you play it again. An archive with several games shows
none, unless you play it with a patch. Home reads the pictures again when you
return from a game or from the games folder.

**Continue** beside a recent game opens it and goes straight back to where you
left off, as **Continue where you left off** does on the [pause
menu](#manage-progress). The game doesn't start from its beginning first, so
nothing that it saves as it starts can get in the way. Choose the game's name to
start it as usual. If the game [continues by itself](#manage-progress), the name
does that, and the button says **Start over**. **Continue** shows only if
Pinch64 kept that point, can still read it, and nothing was saved since in the
game, on its cards or on its Game Boy cartridges. A Transfer Pak needs the
same cartridge on the same port. A cartridge with a clock can reopen from
its save, but **Continue** cannot rewind its clock. A point from **Open
buffered…** is also excluded. It can still show
if you changed a Pak during play. Home looks again when you return from a game,
and opening the game checks everything once more. If the point can't be used
after all, the game waits at its beginning on the pause menu, which says why.
**Resume** then plays it from your save. The kept point stays until you play for
a minute and end the game.

When a recent game is missing, Home looks for it in your games folder by
content, in the background. If you renamed the file or moved it within
that folder, or keep another copy there, the recent game points to that
file and keeps its place in the list. Home looks once when it starts, when
you return from a game and when a listed game fails to open or is
cancelled. This works for games played since Pinch64 began to store their
SHA-256, and not for an archive with several games. Saves follow the game's
content, so they do not depend on where its file is.

**Games folder…** on Home lists the games in one folder that you choose,
and in the folders below it. It reads `.z64`, `.n64`, `.v64`, `.zip` and
`.7z` files, by content, and never changes them. Copies of the same game are one
entry, whatever their byte order or archive. Highlight a game with Up or Down
and press Enter to open it, as if you had picked its file. An archive with
several games is one entry and asks which one to play.

**Choose folder…** opens the system's folder window. When you press it with the
first gamepad, which can't work that window, Pinch64 shows its own list
instead, as it does for every other file or folder a gamepad asks for. It
starts in the folder in use, or else lists your home folder and the drives that
are connected. The bottom face button opens the highlighted folder, and **Up
one folder** goes back. **Other places** leads to your home folder and the
drives from anywhere. **Use this folder** chooses the folder whose name is
shown. When you need a file, the ones you can choose come after the folders,
and the bottom face button chooses one. Back or **Cancel** changes nothing.
Hidden folders are left out. A link shows as a folder, even if it leads
nowhere. The games list looks in the folders below too, but does not follow
links to other folders.

Type in **Search games** to filter the list by file and folder name. Every
word must match, in any order and case. File endings count only with their
dot, such as `.v64`, so "64" finds Mario 64 and not every `.z64` file.
Enter or Down moves to the list without opening a game. Escape clears the
search, and pressed again leaves the panel. Ctrl+F returns to the search.

**Add favorite** puts the selected game at the top of the list. Pinch64
remembers favorites by content, so one stays a favorite when you rename or
move its file, choose another folder or delete the list. An archive with several
games can't be a favorite. Favorites are `favorites.bin` in the profile.

**Add picture…** gives the selected game a picture from a PNG or JPEG file
of yours, up to 32 MB and 8192 pixels a side. A picture that needs more than
256 MB of memory, such as a very large one with 16 bits a color or a very
large progressive JPEG, is refused, and so is an unfinished file. Pinch64
only reads that file and keeps its own copy, at most 512 pixels a side, in
the profile's `artwork` folder. The picture shows beside the list when the
window is wide enough for your text size. **Remove picture** deletes that
copy and never your file. To use another picture, remove the first one. Like
a favorite, a picture follows the game's content, and an archive with several
games can't have one. Pinch64 downloads and includes no game pictures.

A game without a picture of its own shows **Where you left off** there: the
game as the window showed it at the last ending that Pinch64 kept for
**Continue where you left off**. [Manage progress](#manage-progress) says which
endings those are. The picture can stay when an update or changed saves prevent
continuing. Your own picture takes its place, and removing that one brings it
back. A game opened with a cheat file or a patch leaves no picture here, only
on Home.

Pinch64 checks the folder in the background each time you open this
panel, and stops when you leave it. A search for a missing recent game
goes on without the panel, and stops when a game starts. Files with the
same size and time are not read again, so a later check is quick. A drive
that does not answer holds up only the check, and opening the panel again
does not start another one for it. While the folder can't be reached, or holds none
of the listed games, the games stay listed as not found. A file that you
remove from a folder that can be read leaves the list. A check covers up
to 20,000 files and eight levels of folders, and does not follow links to
folders. It says so when it had to leave something out.

The choice is `library-folder.bin` in the profile, and the list is
`library.bin`. Deleting the list only makes the next check read every file
again.

When you pass a game on the command line, Pinch64 prepares it while
the window opens. Play normally starts once the window requests its
first redraw, so you can see more of the opening sequence. If the window
stays minimized, play can start in the background after a short wait.

Use a standard single-volume ZIP with Store or Deflate, or a 7z file with
LZMA2, LZMA or Copy, as 7-Zip makes them for a game unless told otherwise.
Split, ZIP64 and password-protected archives are unsupported. You can leave
the archive intact. A large game in a 7z file takes a few seconds to unpack
each time, and opening stops after 15 seconds. All games in an archive are
unpacked to list them, so several large ones can run into that time limit,
and more than 504 MiB in all is refused. Put such games in files of their
own. A 7z file is also refused when a file in it with a game's extension uses
an unsupported method.

The time limit applies to every game file, archive or not. The size limits
already end the work on a drive that keeps answering. The time limit is there
because some reads have no **Cancel**: the Game Boy cartridge for a Transfer
Pak, and a recovery after you confirm it. In the check of the games folder
it keeps one slow file from holding up the others. A game on a drive that
reads only a few MiB each second can reach the limit too. Copy it to a
faster drive. The limit does not end a read from a drive that does not
answer.

An archive entry and the same game in a raw cartridge file share progress.

If a game can't open, Home shows the reason and focus returns to
**Open game**, which carries the reason for screen readers. The same holds
for the result after copying saves and ending the session, a startup
warning that settings could not be read, and with `--exit-after-game`, how
to return to the launcher. If feedback grows above a focused Home action,
that action stays in view. After deliberately scrolling it out of view, a
keyboard or controller press first reveals it; press again to use it.

Very long names keep both ends of the path. When names match, Pinch64
adds the header version and the first eight SHA-256 digits of the unpacked
entry in its original byte order. The row number distinguishes entries even
when those hints match. If the name is taller than the list, keep pressing
Down or Up to read it before the selection moves on. On controller 1, use
the D-pad, the bottom face button to open the selection and Back to cancel.
Release the button before using it in the game.

## Check for updates

Pinch64 doesn't look for updates by itself. Choose **Check for updates** on
Home to ask GitHub which release is the newest. Home then says whether you have
it. If a newer one is out, press the same button again to open its page in your
browser, with its notes and downloads. Nothing is downloaded or installed, so
follow the steps in the guide of the new version.

The question goes to `api.github.com`. GitHub sees your internet address, as it
does when you visit the release page, and the name Pinch64. Nothing about your
games, your profile or your version is sent. A build that you made from source, or
a package that was never published, is told the newest release only.

The requests use a proxy from your environment variables, or the one address in
the Windows proxy settings. They don't follow a setup script or a list with a
proxy for each protocol. If you use one of those, visit the release page in your
browser instead. Your system checks GitHub's certificate, and Windows may ask the authority that issued
it whether it still counts.

If there is no answer within about 15 seconds, Home says so. Playing never waits
for it and needs no connection.

## Open games from the file manager

On Linux and Windows, choose **Open N64 files with Pinch64** on Home to add
Pinch64 to your file manager for `.z64`, `.n64` and `.v64` files. An application
that opens them now stays the default, and Pinch64 is under **Open with**. If
nothing opened them before, a double-click on Linux then starts the game in
Pinch64. Windows leaves that choice to you and asks: choose Pinch64 there as the
app to always use. If you don’t see it, look at the rest of the list, since
Windows may not recommend it first. ZIP and 7z files stay with your archive
program. Pinch64 never does this by itself.

The game opens with the profile that this window uses, also a portable one, so it
finds the same saves. If you move or replace the application, do it again from its
new place. Until then a file manager on Linux skips the old entry. Windows may
still list it. If another copy of Pinch64 is listed, **Open N64 files with this
Pinch64** takes its place. If you had made that copy the default in your file
manager yourself, the new one is the default too.

While Pinch64 is open, a double-click opens a second window. If the same game is
already open and saves to its cartridge, the second window says so and doesn't
open it.

**Stop opening N64 files with Pinch64** takes it back. Do this before you delete
the application. The change is for your account only and needs no administrator
rights.

On Linux it is one file, `io.github.boburning.pinch64.desktop`, in
`~/.local/share/applications` and an icon in `~/.local/share/icons`. If another
application was the default without a choice of yours, Pinch64 also has your
desktop write that down in `~/.config/mimeapps.list`, where it stays. It uses the
desktop's own tools `gio`, from GLib, and `update-desktop-database`, from
`desktop-file-utils`. Without them it changes nothing and says so.

If Home says that your desktop doesn’t accept Pinch64, you may have removed it
from **Open with** before. Then `~/.config/mimeapps.list` names
`io.github.boburning.pinch64.desktop` under `[Removed Associations]`. Delete that
name there and press the button again.

It asks GLib what opens N64 files now, like the file managers of GNOME, Xfce, MATE
and Cinnamon. KDE decides in its own way: if several other applications open N64
files there and you never chose one, check afterwards which one is the default.

On Windows it is the key `Software\Classes\Applications\pinch64.exe` in
`HKEY_CURRENT_USER`, by the name of the program’s file. Windows makes the same key
if you once picked `pinch64.exe` yourself for a file. Home then offers to put this
Pinch64 there, with the profile and all three types, and **Stop opening N64 files
with Pinch64** removes the whole key. Take Pinch64 back before you rename
`pinch64.exe`: under its new name it doesn’t see the old entry.

If the path of `pinch64.exe` or of the profile contains a percent sign, Home has
no such button, because Explorer would read it as something else. If you chose
Pinch64 as the app to always use, Windows remembers that. It counts again when you
add Pinch64 later, so choose another application first if you don’t want that.

With several windows open, the first change counts. A window that still shows the
old button changes nothing, says so and shows what is set now.

## Launch from another program

A game launcher can start Pinch64 with one game and get control back when
that game ends:

```sh
pinch64 --exit-after-game "/path/to/game.z64"
```

Pass the full path as one argument; spaces and non-ASCII names work. Add
`--profile DIRECTORY` only to use another profile: without it a launched
game uses the same profile, saves and settings as one opened from Home.

When the game ends after running cleanly, by **End game** (or **End
anyway**, which you confirm), or by closing the window during play,
Pinch64 exits with status 0. When the game stopped with a problem and
you end it, Pinch64 exits at once with status 3. If the game cannot be
opened or an archive choice is cancelled, or you copy its saves elsewhere
because they could not be written, or a movie write failure is still
shown when play ends, Pinch64 stays on Home with the message
and exits with status 3 when you close the window or press the bottom
face button on a gamepad, even if you play another game first. If
the player's worker fails, Pinch64 also stays on Home with the message
and exits with status 3 when you close the window. Status 2 means a
wrong command line, 1 that Pinch64 itself could not run, for example
without a display, and 101 that it broke off with an internal error, which
a missing system library can cause. In these cases Pinch64 also says why. On
Windows it shows a window that has to be closed first. On Linux it sends
a desktop notification, unless it was started in a terminal, and waits
for the desktop for up to three seconds. A launcher on Windows must wait
for the process to exit. Without `--exit-after-game`, ending a game
returns to Home as usual.

Add `--fullscreen`, which also needs the game, to play it in fullscreen
from the start. F11, Alt+Enter or **Exit fullscreen** in the pause menu
return to a window, and ending the game leaves fullscreen as usual. If the
game cannot be opened or an archive choice is cancelled, the window stays as it
is, also for the next game.

### ES-DE

ES-DE 3.5 on Linux can start Pinch64 with these two files in its
`custom_systems` folder, usually `~/ES-DE/custom_systems`. In
`es_find_rules.xml`, name the Pinch64 program. The static path can be the
player AppImage; ES-DE accepts wildcards there, for example
`~/Applications/Pinch64-*-Linux-x64.AppImage` for the preview
releases:

```xml
<?xml version="1.0"?>
<ruleList>
    <emulator name="PINCH64">
        <rule type="systempath">
            <entry>pinch64</entry>
        </rule>
        <rule type="staticpath">
            <entry>/path/to/pinch64</entry>
        </rule>
    </emulator>
</ruleList>
```

In `es_systems.xml`, give the Nintendo 64 system a Pinch64 command:

```xml
<?xml version="1.0"?>
<systemList>
    <system>
        <name>n64</name>
        <fullname>Nintendo 64</fullname>
        <path>%ROMPATH%/n64</path>
        <extension>.n64 .N64 .v64 .V64 .z64 .Z64 .zip .ZIP .7z .7Z</extension>
        <command label="Pinch64 (Standalone)">%EMULATOR_PINCH64% --exit-after-game --fullscreen %ROM%</command>
        <platform>n64</platform>
        <theme>n64</theme>
    </system>
</systemList>
```

This entry replaces ES-DE's own `n64` entry. To keep its other emulators,
copy that entry from `resources/systems/linux/es_systems.xml` in the ES-DE
3.5 source, since the installed copy is inside the AppImage, and put the
Pinch64 `<command>` line first: ES-DE uses the first command unless you
choose another under **Other settings › Alternative emulators**. Leave
out the extensions Pinch64 does not open, such as `.ndd`.

On Linux, ES-DE waits for Pinch64 to close but does not see its exit
status, because it runs the command as a shell background job. When a
game cannot be opened, Pinch64 shows why; press the bottom face button
on a gamepad, or close the window, to return to ES-DE.

## Controls

Choose **Controls…** on Home or in the pause menu to check your current
keys and shortcuts. It starts with the keys that play the game and the default
gamepad layout. Scroll with Up and Down. Press Escape to return. You
can also use the first gamepad's D-pad, the bottom face button to choose
and Back to return. It also moves through the pages for playing with another
player, opens a small keyboard on a text field, and chooses files and folders
from a list in the player.

These are the defaults.

| Action | Keyboard on controller 1 |
| --- | --- |
| Analog stick | Arrow keys |
| Half tilt while held, for example to walk | D |
| A, B, Z | X, C, Z |
| Start | Enter |
| Pause | Escape |
| Quick save | F2 |
| Quick load | F1 |
| Next state slot | F3 |
| Previous state slot | Shift+F3 |
| Screenshot | F10 |
| Fullscreen | F11 or Alt+Enter |
| Frame advance | F9 |
| GameShark button while held | F7 |
| Mute on or off | F4 |
| Quieter or louder | F5 or F6 |
| Fast forward while held | Tab |
| Fast forward on or off | Shift+Tab |
| Slow motion while held | F8 |
| Slow motion on or off | Shift+F8 |
| Rewind while held, once turned on | \` |
| Move between menu controls | Tab or Shift+Tab; normally Down or Up on Home and in the pause menu |
| Read more of a Home or pause-menu notice | Page Down or Page Up; Down or Up when the notice and its first action don't fit together |

On the first gamepad, hold Back during play and then press the right trigger to
fast-forward, or the left trigger for slow motion. Hold Back and press the
right bumper to quick save, the left bumper to quick load, the left face button
(X on Xbox-style pads) for the next state slot, or the top face button (Y) for
a screenshot. Hold Back, then hold the right face button (B) as the GameShark
button, or left on the D-pad to rewind. Hold Back and press up on the D-pad to
[switch to the previous game](#manage-progress). **Gamepads…** ›
**Controller 1 controls** lets you move these nine shortcuts and assign
**Frame advance**, which starts **Unassigned**. Choose a button or trigger.
Choosing one another shortcut uses swaps them, so the other shortcut can
become unassigned. During play Back pauses when you
release it, unless a shortcut acted while you held it. A button or trigger you
were already holding, such as Z, stays in the game, so you can still pause
while holding Z. A shortcut's button or trigger stays out of the game until you
release it. Only Shift toggles a speed; Tab or F8 with Ctrl, Alt or another
modifier does nothing during play. The Keyboard panel can move fast-forward,
slow motion and rewind to other keys, and quick save, quick load, the next state slot,
frame advance, screenshot, fullscreen, the GameShark button and the volume keys
to other function keys. Shift with the key for the next state slot always goes
to the previous one. Escape and Alt+Enter stay fixed. Choosing a key another
control has swaps them, unless that control can't use the other key: a hotkey
can only be F1 to F12, because the pause menu uses Tab, \` and punctuation for
navigation or typing. The keys named in this guide are the defaults.

Press F10 during play or on the pause menu's first page to save the game
picture as a PNG in the profile's `screenshots` folder, named after the
game and the local time. "Screenshot saved" confirms it. The file has the
resolution the game is drawn at, with lines or columns repeated to the 4:3 shape the
player shows (640x240 saves as 640x480), without the window or menus. A picture
with [Wider 3D view](#wider-3d-view) is stretched to 16:9 (640x240 saves as
854x480).

Press F5 or F6 during play or on the pause menu's first page to make the game
quieter or louder in steps of 10%. Hold the key to go on. F4 mutes the game, and
F4 again or a change of the volume ends that. **Volume** in the pause menu turns
it down in steps of 20%, and after 0% back to 100%. The volume applies to every
game and is kept for the next start; a mute is not. Together with another player
it changes only your own computer. It comes on top of the volume that your
system gives the player. If you updated and one of these keys already had
another use, that stays, and the volume key took a free one. The Keyboard panel
shows which.

When you switch to another window, the game pauses, because its controls only
work while the player has the focus. When you come back, play resumes and
you can use the keyboard again without clicking the picture. Release any keys
you held while away and press them again. If you paused before switching,
the pause menu stays open. You also get the menu if gamepad 1 went missing
with **Pause on disconnect** on, or if a memory card needs your attention.
To let a game run beside other work, choose **Starting and pausing…** in the
pause menu and set **In another window** to **Keep playing**. This is saved in
the profile and applies to every game. Games over the network and frame advance don't pause this way.

While a game plays, the player asks the system to keep the screen on, because
computers don't count a gamepad as activity. When you pause, hold the game for
frame advance or go to Home, your usual settings apply again. They also apply
while a two-player game waits for a lost connection. On Linux this needs a
desktop that offers the `org.freedesktop.ScreenSaver` service, or an X11
session. Some small Wayland desktops have neither. Windows can still start a
screen saver, if you use one.

If the screen went dark on Home or in the pause menu, the first gamepad's
directional pad or Back turns it back on, if the desktop supports that. In the
pause menu Back also resumes the game. A locked screen stays locked.

The mouse pointer disappears after two seconds without movement over the
picture. Move the mouse or pause to see it again.

Press F9 during play to hold the game for frame advance. The picture
stays and no menu opens. Each later F9 runs the game to its next video
field with the controls you hold at that moment, then holds again.
Controls reach the game only while it has keyboard focus. Click the
picture first if a header button has focus. The header counts the fields
in place of the game name. In fullscreen, a small notice in the top-left
corner counts them. A field is one N64 video field, and
the game may not draw a new picture in every field. When the video is
blank, a step can end without a field, and the notice says so. Stepping
is silent and rumble stays off. Saves are written as in play. Press
Escape to pause, and choose **Resume** to return to normal play.
On gamepad 1, hold Back and press your frame advance button to hold the
game. Release and press the button again for each field. Holding it
doesn’t repeat. Release both, tap Back to pause, then choose **Resume**.
Frame advance is unavailable in rooms and while running toward a Pak change.

Hold Tab during play to run the game as fast as this computer allows, as
in many other emulators. Releasing it returns to normal speed at once.
Shift+Tab turns fast-forward on until you press it again. During play Tab
does not move focus; press Escape to pause and use the menu. Sound is muted
during fast-forward unless you turn it on (see below). A notice in the top-left corner of the picture shows
the measured speed, such as "Fast forward 3.2×". The picture updates about
60 times a second, or every field when the computer is slower than that.
The game itself runs every field, so saves, timers and controls behave as
in normal play, only sooner.

**Settings…** on Home has the settings that apply to every game: the volume,
the size of Pinch64's own text, what happens in another window, when a game opens
and when Pinch64 starts, the picture, and speed and rewind. The pause menu has
them too. A change is saved at once and the next game uses it. A game with its
own [picture settings](#controls), or its own choice for **When this game
opens**, keeps them. If a setting can't be saved, the page says so and nothing changes, except
that a new volume lasts until you close Pinch64. **Back**, Escape or the
gamepad's Back returns to Home. A dropped file opens only on Home itself.

On Home, open **Settings…** and choose **Appearance**. **System** follows
your desktop by default. Choose **True black** for black backgrounds in
Pinch64, including the space around the game. This works on any display.
Your profile remembers the choice. High contrast takes priority while it is
on. The game picture, screenshots and desktop file chooser stay unchanged.

**Text size** makes the text of Pinch64's own pages, menus and notices up to
twice as large as the desktop's, in steps, and after 200% goes back to 100%. The
game's picture and the text in the game stay as they are. It is in **Settings…**
and in the pause menu. While you play with others, it changes only your computer,
and the game must be paused.

**Speed and rewind…** in the pause menu holds the choices for the controls
below, and **Starting and pausing…** the ones for another window, opening a game
and starting Pinch64. **Back to pause menu**, Escape or the gamepad's Back leaves
a page.

To go back after a mistake, first set **Rewind** under
**Speed and rewind…** to **Last 30 seconds**. From then on the player keeps the last 30 seconds of play in
memory, which takes up to about 400 MB and about 10 milliseconds every
second, so it is off by default. Hold \` to go
back: the picture steps back a second at a time, several times a second,
without sound, and a notice says how many seconds that is. Let go to play on
from there. Rewind never goes back past the game's last save, or one to a
Controller Pak or Game Boy cartridge, so no saved progress is lost; the notice
says when that stops it. A game that saves all the time can hardly go back, and
one with a Game Boy cartridge that has a clock can not.
Loading a state and restarting start a new 30 seconds. Rewind wins over
fast-forward and slow motion.

Hold F8 to play in slow motion, also muted, or press Shift+F8 to turn it
on until you press Shift+F8 again. Under **Speed and rewind…**,
**Fast-forward limit** cycles through Unlimited (the default), 150%, 200%,
300%, 400% and 500%, and **Slow-motion speed** through 25%, 50% (the default) and 75%.
**Fast-forward sound** turns on sound during fast-forward. It is shortened
to the game's speed at its usual pitch, up to about five times normal
speed; faster than that it plays in short pieces. Each choice is saved in the
profile at once and applies to every game. A
limit only caps fast-forward; it cannot go faster than this computer
allows. Fast-forward wins while both are on.
Pausing, frame advance or switching to another window turns both off;
press the key again to continue. The picture left on screen when
fast-forward ends can be a fraction of a second behind the game until the
next field. None of these keys can be assigned to a game control. To use
other keys, choose **Fast-forward**, **Slow motion** or **Rewind** near the end of
the **Keyboard** list and press Tab, `, F1 to F12, or a
punctuation key. Shift with a new speed key toggles, as with Tab and F8.
Choosing the key of another speed control or hotkey swaps them, unless
a hotkey would get Tab, \` or punctuation, and **Reset all keys** restores
Tab, F8, \` and the hotkeys as well. A
trigger that changes speed stays out of the game until you release it.

**Picture…** in the pause menu holds the choices for how the player draws the
picture. Leave the page in the same way.
You can see the effect of all but **Game resolution** and the two wider view choices
behind the menu.

- **Picture size.** **Fit** (the default) is the largest 4:3 picture that
  fits, or 16:9 with [Wider 3D view](#wider-3d-view). **Whole multiple** is the
  largest such picture whose height is a
  whole multiple of the game's lines, such as 960 for a 240-line game on a
  1080-line screen, with a wider border. A window too small for one
  multiple uses Fit. **Stretch** fills the window and changes the
  proportions; it does not show more of the game.
- **Crop edges.** Many games leave black or unfinished pixels at the edges,
  which a television hid. **2%** to **8%** leaves out that much of the
  picture at every edge and enlarges the rest to the chosen size, in the same
  proportions. It cuts anything a game draws there, such as a score, so it is
  **Off** by default. With Whole multiple the lines that are left decide the
  multiple, so the picture can also get smaller: 880 instead of 960 for a
  240-line game at 4% on a 1080-line screen. With Smooth, a trace of the
  nearest cut pixels can blend into the outermost line.
- **Picture scaling.** **Smooth** (the default) blends neighboring pixels.
  **Sharp** keeps hard pixel edges. Together with Whole multiple every line
  is equally tall, except at an odd multiple in an interlaced picture or at
  double **Game resolution**.
  Columns can still differ in width, for example with 288-line PAL pictures.
  Without a usable graphics card, or with `SLINT_BACKEND=winit-software`,
  the window always draws hard edges and some lines can be a pixel taller.
- **Television lines.** **Light** or **Strong** darkens the gaps between the
  game's lines, as many televisions did, and the whole picture with them.
  It is **Off** by default. The gaps are most even with Whole multiple. They
  need two and a half screen pixels for each line, such as a picture 600
  pixels tall for a 240-line game, or exactly two. Between and below those
  sizes the picture shows no gaps and is not darkened.
- **Soften flashing.** **On** dims the picture while a large part of it
  flashes about three times a second or faster. The picture brightens again
  within about two seconds after that, or later if large, slower blinking
  follows at once. Flashes to and from strong red also lose some color. It is
  **Off** by default. It looks at each picture as it comes, so the first
  flashes are shown. It doesn't cover smaller flashes, stripes and patterns,
  or parts that swap brightness, such as alternating lights. Fast cuts can dim
  the picture too. This follows the limits of a web guideline, but it is not
  medical protection: if flashing can harm you, don't rely on it.
- **Game resolution.** **Double** draws the game with twice as many pixels in
  each direction, so 3D shapes get finer edges. Flat pictures and text that the
  game draws from small images stay as they are. An interlaced picture gets
  them only across. It is **Original** by default.
  A change takes effect when you open the game again, and the row says so until
  then. Double needs a faster graphics card and more of its memory: choose
  Original if a game slows down. If the graphics card can't start it, the game
  opens at its original resolution and a message says so. After you load a state
  or go back, a picture that the game doesn't draw again keeps its original
  detail. In a game with another player, both always play at the original
  resolution.

These choices, from **Picture size** to **Game resolution**, are saved in the
profile at once and apply to every game. To change them for one game, set
**Picture settings** to **This game** first. The first time, it starts from what
you see. A changed or patched copy counts as another game. **Every game**
returns to the shared choices and keeps the game's own for later. A line below
the row says so, and **This game** brings them back. To start them over, or keep
none, choose **Delete this game's own picture settings…**, the next row. It asks
first, and the game returns to the shared choices. If this game's own settings
are damaged, or a newer version of Pinch64 saved them, the game has the shared
ones and the row says **Repair this game's…**. You can't edit the shared
choices here, so a change you meant for this game can't reach every other one.
Choosing the row asks first. The game then uses the shared settings, and you
can give it its own again. The old file stays in the profile under a name that
ends in `unusable`, with a number if there is an earlier one. A newer version
doesn't look for it there, so update Pinch64 instead if you want to keep those
settings. While you play with another player, the row only says what is wrong:
repair or delete the settings when you play by yourself. If the file can't be opened at
all, there is nothing to repair. Check the profile folder and open the game
again.

### Wider 3D view

**Picture…** in a paused game that you play alone also has **Wider 3D view for
this game**. It is **Off** by default. Changing **Picture settings** or
repairing or deleting this game's picture settings leaves it as you chose it.
When it is on, the game draws a third more at the sides of its 3D scenes, and the
player shows the picture at 16:9 instead of 4:3. It takes effect when play goes on,
and stays on when you open the game again. The first few pictures after a change
can have the wrong shape, because the game drew them before. So can those that you
see while you go back with rewind to before the change.

With **Wider 3D view** on, **Keep scores and menus in shape for this game**
appears below it. This second choice starts **Off**. Try it if scores, menus
or title pictures look stretched. Some games look worse or run slower. Small
letters can lose strokes and parts of a picture can move apart. Some pictures
stay wide. After you load a state or turn on the correction, a score or menu
can look wide for a while before it returns to shape.

Turning off **Wider 3D view** also stops the correction. The game remembers
your choice for next time. Both choices apply from the next field, including
after loading a state or using **Continue**. Neither applies in rooms or
replays. Turn off **Wider 3D view** to record.

Here is what to expect with **Wider 3D view** alone.

- Scores, menus, text and painted backgrounds look a third too wide, because the
  game still draws them for 4:3. In about one game in four, some pieces move
  apart, such as a name label and its player.
- Some games leave out objects or scenery at the sides, because they don't expect
  them to be in view. With painted backgrounds, characters can stand in the wrong
  place.
- In some games nothing more is shown, and the whole picture is stretched. In a few,
  menus or a sky get narrower and leave black bars. Turn it off for those.

In a [check with 30 games](https://github.com/boburning/pinch64/issues/499) that had
no part in making it, 24 reached a 3D scene. 14 showed more, six more did so with gaps
at the sides, and four changed only in part. An independent look at still pictures
found 17 of the 24 better on a 16:9 screen than with black bars, five no different
and two worse. Of the six without a 3D scene, one looked worse and none better. An
earlier build, tried on 40 other games, left five unchanged.

Both choices can affect play. With **Wider 3D view**, drawing more of a scene
can change when the game reads a button or plays a sound. **Keep scores and
menus in shape** changes pixels in the game’s own memory. If the game reads
those pixels back, it can get a different answer.

Turning a choice off can’t undo what the game has already done. If play
changes, turn it off. If you can still load a state from before you turned
it on, try that part again. A state keeps the pixels the game drew,
so you may see the old picture again when play resumes. To compare from the
beginning, choose your settings before restarting. Restarting loses unsaved
play.

Saves and states work with either choice. Players sharing this computer
can use both choices together. If the wider view setting is damaged or from
a newer version, the row resets it and the old file is kept.

The other picture settings don't change what the game does or its own
filtering. Screenshots have the resolution that the game is drawn at and the
shape of a wider view, and nothing else from this page.

Open **Keyboard…** while paused, or **Controls…** and then **Change keys…** on
Home, to see and change all current bindings. Game controls,
Tab and punctuation use physical US keyboard positions. For F1 to F12,
the player and editor use the function key your desktop sends, including
when you bind one to a speed control. Choose a control and press an
unmodified key. While waiting for a key, use Page Up and Page Down
or Up and Down on the D-pad to read the prompt. Escape or Back cancels.
Using an assigned key swaps the two controls. If a hotkey cannot take
the old key, change that hotkey first. Changes save immediately.
**Reset all keys** restores this profile’s game keys, speed keys and hotkeys
immediately. It leaves gamepad bindings and speed limits alone. If the speed
settings can’t be read, **Reset game keys** restores only the game controls.
The game keys save first. If the second save fails, the game keys stay
restored and the panel says which keys it couldn’t save.
**Left-hand keys** and **Right-hand keys** move every game control within
reach of one hand: the stick on W A S D with Start on R, or on I J K L with
Start on Enter, and A on Space in both. Change any key afterwards as usual.

Keys tilt the stick all the way. Hold **Half tilt** (D, or C and P in the
left-hand and right-hand keys) with them to tilt it half way, which many games
read as walking instead of running. It leaves gamepads alone. If you updated
and your keys already use that key, they stay, and **Half tilt** takes a free
letter. The Keyboard panel shows which.

Use Back on controller 1 to pause. On Home and in the pause menu, use the D-pad
to move focus, the bottom face button to choose an action and Back to leave a
page. So you can start a recent game or one from your games folder without a
keyboard. Hold a direction to keep moving. In the folder's list, up and down
choose a game, and left and right leave the list. On pages with more to read,
such as **Game setup…**, up and down scroll, and left and right move focus.
The same applies on Home or the pause menu when long notices and the first
usable action no longer fit together. Scrolling keeps the current action
focused without using it. Left or right chooses another action. When the
notices fit again, up and down return to ordinary action navigation.
When a gamepad asks for a file or folder, as with **Open game**, Pinch64 shows
its own list instead of the system's window. If you scroll a focused button out
of view, pressing Enter, Space or the bottom face button brings it back into
view. Release and press again to use it.

To type with a gamepad, such as in **Search games**, move to the text field and
press the bottom face button. Pinch64 shows letters and digits. Move with the
D-pad, press the bottom face button for each one and choose **Done**. Back or
**Cancel** leaves the text as it was. The keyboard has no accents or capitals,
and searches need no capitals. An invitation to a room is too long to type this
way: paste it, or use **Find a game nearby…**. It also has no brackets, which
an IPv6 address needs when you give it a port.

On Home, **Gamepads…** names each gamepad that Pinch64 found and its controller,
also when you connect one while the page is open. Choose **Controller 1
controls** and so on to change the buttons, dead zone and toggle or repeat
buttons for every game. Controller 1 is there without a gamepad too, because its
toggle and repeat buttons also apply to the keyboard. You can also set
**Pause on disconnect** there. To correct a stick's center or travel, or give one
game its own buttons, open **Gamepads…** while paused.

To move a gamepad to another controller, choose **Select gamepad 2**, for
example, and then where it goes: **Move to controller 1**, or **Swap with
gamepad 1** if another one is there. This works on Home and while paused. On
either page, tilt the left stick to identify the pad. Moving a gamepad leaves the
keyboard on controller 1 and keeps each Pak in its original port.

Pinch64 remembers which of the gamepads comes first. When the same ones are
connected again, on Home or at the next start, they are in that order. A gamepad
that is connected alone is controller 1. If you swapped two different gamepads
and disconnect the first one on Home, the other one is controller 1 until the
first returns.

Connecting or disconnecting a gamepad during a game leaves the others in place,
even while paused. When you return to Home, Pinch64 uses your order again. If
the first gamepad is still missing, the other one can run the menus.

Pinch64 can't tell two gamepads of the same kind apart, so it doesn't remember a
swap of those. It doesn't remember one during a game with another player on
another computer either.

Some controllers and adapters don't tell a program which button is which.
**Gamepads…** names such a controller. Many have a mode switch or button, such
as X and D, and work in the other position. For the others, choose **Set up…**
in **Gamepads…** on Home. Pinch64 asks for one N64 control after another. Press
the matching button, or choose **Skip this one** if there is none. The last
question is for the button that opens the pause menu. The controller works right
after that, also the next time you connect it. **Set up again…** corrects a
mistake. The keyboard and mouse work all the time, and **Cancel** changes
nothing.

If gamepad 1 disconnects, hold Back and press the bottom face button on
the returning gamepad when prompted. You can also open **Gamepads…**
and choose **Reconnect**.

Games use the N64 buttons very differently. To give one game its own, open a
controller's controls while it is paused and set **Buttons** to **This game**.
They start as the ones you use now, and what you change from then on stays with
this game, on all four controllers and also when you play it with another
player. **Every game** returns to the shared buttons and keeps the game's own
for later. **Delete this game's own buttons…**, the next row, asks first and
then deletes them for all four controllers. A changed or patched copy counts as
another game. The stick, toggle and repeat buttons, Back shortcuts and keyboard
keys are the same in every game. If this game's own buttons are damaged, or a newer version of Pinch64
saved them, the page says so and offers **Repair this game's own buttons…**. It
works as for the picture settings above, and until then no button can change.

Button bindings, dead zone and the full tilt setting stay with the port.
If the stick drifts, let it rest before capturing its center. Increase
the dead zone if needed. If the stick cannot reach full tilt, measure
its travel around the outside edge or reduce the full tilt threshold.
Captured center and measured travel follow that gamepad until it
disconnects, its device mapping changes or the game ends.

**Toggle and repeat buttons** on a controller's controls page lists the 14
N64 buttons. Choose one to go from **Hold** to **Toggles** to **Repeats**. A
button that toggles stays pressed after one press and lets go on the next, so
you don't have to hold it. A button that repeats is pressed again and again
while you hold it, so you don't have to tap it: up to ten times a second in a
60 Hz game and about eight in a 50 Hz one. The presses are slower in a game
that checks its controllers less than once in three refreshes of the
television. A game that checks more often than it reacts can miss them when it
runs slowly. While playing with another player, and after that player has left,
a button that repeats is an ordinary button.

Both are saved per port in `toggles.bin` and apply to every device on that
port, including the keyboard on controller 1. In movie practice, both act
as ordinary buttons. Pausing or leaving the game
picture lets go of every toggle, and a gamepad that disconnects lets go of its
controller's toggles. **Make every button ordinary again** clears both.

## Play with another player

Up to four people can play one game from two to four computers on the same
network, or [over the internet](#host-over-the-internet).
Every computer needs the same game file and the same Pinch64 download. For a
game with a BPS patch, all choose the patch in place of the game, then the
game it is for. The patch must be the same file too.

1. One player chooses **Play with another player…** on Home, then **Host a
   game…** and a game, and waits.
2. The other player opens the same panel, chooses **Find a game nearby…**,
   then the game in the list, and picks the same game.
3. Both screens show a six-digit code. Compare them, for example out loud.
   If they are the same, the host chooses **Let them in**. If not, somebody
   else is asking or listening: choose **Turn them away**.

The list shows a network address, because a waiting game does not tell the
network who plays what. It is up to the host to check the code. The guest
still sees it for 20 seconds after the game starts, and in the menu after
that; end the game if the host did not see that code. A host can be asked
ten times, then takes only an invitation.

If the game does not show up, use an invitation. The host chooses **Copy
invitation** and sends it, for example in a message, and the other player
chooses **Paste invitation** and **Join a game…**. No code is needed.
Whoever has the invitation can join while the host waits, so send it only to
those you play with. Every room has a new one.

Before **Host a game…**, the host can set **Players on this computer** and
**Players on the other computer**, up to four in all. The host's players come
first, so with two on each, the guest computer has players 3 and 4. The game
says at its start which players are on this computer, and the pause menu keeps
it. So it does with the warning about changed or damaged start-up code. On each
computer, the first player uses the keyboard and gamepad of controller 1, the
second the gamepad of controller 2, and so on. The controller of a player
without a gamepad rests.

With **Other computers** the host lets two or three computers join, and one
player plays on each of them. If two people share one of the computers, host
the game there. All use the same invitation, or ask one after the other to be
let in, and become players in the order in which they join. The host sees how
many are here, and the game starts for all once everyone is. Until then,
whoever leaves makes room for another one. The host's computer passes on what
everybody presses, so choose the one with the best connection.
[What differs with three or four computers](#three-or-four-computers) is below.

The first gamepad belongs to controller 1. If the first player uses the
keyboard and the second one the only gamepad, choose **Gamepads…** on Home or
while the game is paused to move it to controller 2. A gamepad that was
disconnected during the game is reconnected there while it is paused. Controls can't be edited during such a game.

The game starts once both are ready. If a game file, patch or download
differs, both are told, and the guest can try again.

The host's computer keeps the progress of a game together, apart from
everybody's own saves, which never change. The next time that computer hosts
the same game, it goes on from there. If another one hosts, it does not. The
first game together starts from the beginning.

A game that has no save on its cartridge, or can't keep its progress there,
finds a Controller Pak in controller 1. The host's computer keeps that Pak in
the same way, one for each game and apart from the numbered Controller Paks. Other games get none, so extras that
they keep on one, such as ghosts, are not there. No controller has a Rumble
Pak.

Before **Host a game…**, **Start from** can be changed for one game:

- **Your last game together** goes on as described above.
- **Your save** starts from a copy of the host's own save, to play with what
  they have unlocked. The copy is of the save from playing alone without
  cheats, also when the room has cheats. A game that saves only on a
  Controller Pak can't start from it. One with a little on the cartridge
  starts from that and a new Pak.
- **The beginning** starts over.

With the last two, new progress replaces that of the last game together, as
soon as the game saves. A game with cheats keeps its progress apart from one
without, and starts it as a copy of that. Damaged progress is not replaced
but moved to a `damaged` folder beside it in the profile's `together` folder.
Every other computer gets a copy of what the game starts from once the game,
patch and download agree, uses it for that game only and does not store it.
If the host's computer can't write the progress, for example because its disk
is full, the last progress that it wrote stays, and the game and its menu say
so. Pinch64 keeps trying, and asks before **End game** or closing the window
would lose what is not saved. Closing it again then ends the game and closes
the window.

To use that progress outside such a game, the host pauses once the game has
finished saving and chooses **Copy progress…** and a folder. Pinch64 makes a
new `Pinch64-together-1` folder in it, or the next free number, and replaces
nothing. The copy has what the game kept so far, with its cheats if it has
any. Keep the files in the folder together. To play alone from the copy, import
it under **Game setup…**: a `.sav` file with **Import cartridge save…**, a `.mpk`
file with **Controller Pak files…**. The copy does not change how the next game
together starts. The guest does not have this choice.

To play with cheats, the host first chooses **Add cheats…** and a
[cheat file](#play-a-game-with-cheats), turns on the ones to use, and then
chooses **Host a game…**. The cheats act for everyone, and the other player
needs no file. The game says at its start, and in the pause menu, that cheats
are on. They can't be changed during the game.

**Esc**, **Menu** or Back on the gamepad pauses the game on both computers, and
both get a small menu. Either can resume or restart the game for everyone, or
end it for the players on that computer. A game known to need its Controller
Pak does not restart while it saves there, and says so. Losing the gamepad of
controller 1 pauses it too, if it was the only gamepad on that computer and you
kept that setting on. Save states, frame advance, fast-forward, slow motion,
rewind and the GameShark button do not work here. Screenshots, fullscreen and the volume
keys do. If the connection stalls, the game waits for the other computer. If
its players leave, you can keep playing, and their controllers rest.

While the game is paused, **Picture…** changes how this computer alone draws
it. You can use the [picture settings](#controls) for all games or just this
one. **Game resolution** and both [wider view choices](#wider-3d-view) are
unavailable. Everyone plays at the original resolution with the original view.
The page closes when someone goes on with the game,
and when the menu has news, such as a lost connection. **Text size** is for this
computer alone too.

If the connection is lost for more than five seconds, **Connection lost**
comes up on both computers. The game stands still and goes on by itself, where
it stopped, soon after they reach each other again. **Keep waiting** closes
the menu, **Play on without them** goes on alone, and **End game** ends it. The
other computer also waits like this if Pinch64 was closed there by a crash,
and a player can't come back into a game that way. After one computer chose
**Play on without them** or **End game**, the other one often can't be told, and
its player has to choose too.

The other computer can also stay connected and still stop answering, for
example if Pinch64 hangs there. After five seconds, **No answer** comes up for
the host with the same choices. It goes away when the other computer answers,
and the game goes on where it stopped. Only the host gets this choice.

Both computers run the
game themselves. Should the two games ever stop matching, both stop and say
so; host it again to go on.

Everyone's controls answer about 33 ms late, so that they reach the other
computer in time. On a slow connection, measured before the game starts, that
is longer. It does not change during a game. The pause menu says how much it
is, and how long the connection takes to the other computer and back.

The games run in step, so the slowest computer sets the speed. If the game ran
below 95% of its speed in the last seconds, the pause menu says so, and whether
this computer, the other one, both or the connection is too slow. If Pinch64
can't tell, it says that instead. When the game stands still because the other
computer does not keep up, the message on the game says so too.

The computers connect directly and nothing goes through a server. Pinch64
looks for games only while that list is open, and can be found only while it
waits for a guest. Some networks, often those for guests, keep computers from
finding each other. The invitation lists up to eight addresses of the host's
computer, also those of a VPN, and the other computer tries them in turn. It
has to reach only one. The host's firewall must let
Pinch64 receive UDP, and so must the other player's to find a game; allow it
when Windows asks.

### Three or four computers

Everything above holds, with these differences:

- Anyone can pause, resume or restart the game for everyone.
- When a player leaves, the others keep playing and are told who is gone. That
  controller rests, and the player can't come back into this game.
- When the connection to one player is lost, everybody waits and sees whose it
  is. **Connection lost** comes up for that player and for the host. Only the
  host can choose **Play on without them** for the others. That gives up
  everyone whose connection is lost or who doesn't answer at that moment.
- When a player's computer doesn't answer, **No answer** tells the host whose it
  is. The others see that the game waits.
- When the host leaves, the others can only play on alone, each without the
  rest. When only its connection is lost, they can also wait for it.
- If one game no longer matches, it stops for everyone.
- The host's pause menu tells how long the slowest connection takes, and
  everybody else's how long the one to the host does.

On December 26, 2026, four players joined, paused, lost and regained a
connection and left on four simulated computers. Three or four physical
computers were not tried yet.

### Host over the internet

The simplest way to play from two homes is a VPN that connects both computers:
its address is in the invitation, and nothing else has to be set up in Pinch64.

Without one, the host's router has to send what comes to one of its UDP ports on
to the host's computer:

1. On the router, forward a UDP port to the host's computer. Pinch64 suggests
   26464, and any from 1024 to 65535 works.
2. In Pinch64, choose **Play with another player…**, then **Host over the
   internet…**. Enter the address that the router has on the internet, which its
   own pages show, and the port. If the port outside is another one than on the
   computer, add it to the address, such as `203.0.113.7:40000`. An IPv6 address
   of the computer itself works too, if the router lets the port through. With a port, write it as
   `[2001:db8::7]:40000`.
3. Choose **Use for the next game**, then **Host a game…**, and send the
   invitation to the other player.

This is on until you leave the panel or a game starts. Pinch64 remembers the
address and port, but a home's address can change, so check it before you host.
Players nearby then need the invitation too: nobody can ask to be let in without
it. Pinch64 can't test the way from outside. If the other player gets no answer,
check the forwarded port, the address and the firewall on the host's computer.
Some internet providers share one address between many homes, and then
forwarding a port has no effect.

Two homes far apart have a slower connection, so everyone's controls answer
later. This was tried on one computer with a stand-in for the router, not yet
between two homes.

## Play a game with a patch

Translations and other changes to a game are often shared as a patch: a
small file that turns one exact game into another. Choose **Open game** on
Home, pick the `.bps` patch, then the game it was made for. Dropping the
patch on Home, or **Open with a patch…** in **Game setup…**, does the same. A
launcher can pass the patch instead:

```sh
pinch64 --patch "/path/to/translation.bps" "/path/to/game.z64"
```

Pinch64 only reads both files and makes the patched game in memory. If the
patch is not a complete BPS file, or was made for another game or another
revision of it, Home says so and nothing starts. The game's byte order does
not matter, and it can be in a ZIP.

A patched game keeps its own cartridge save and its own saved Game setup, so
the original's progress stays as it was. Numbered Controller Paks are shared
between all games, patched or not. **Recent games** lists the patched game
beside the original, and starts it again with the same patch. That entry
needs both files: it says when one is missing, and looks for a moved game,
not for a moved patch.

Only BPS patches work, one at a time. A patched game doesn't get the
original's [exact-file accessory
recommendation](../../docs/HARDWARE_RESEARCH.md#controller-accessory-recommendations).
If it doesn't vibrate, choose a Rumble Pak in Game setup. To bring a save into a patched game, see [Manage
progress](#manage-progress). Pinch64 can't tell whether a patch is a good
one, and it neither finds nor downloads patches.

## Play a game with cheats

Put GameShark codes in a text file, one on each line. A name in brackets
starts a cheat you can turn on and off, and `#` starts a comment:

```text
# Example only: use codes made for your game and version
[Infinite lives]
80123456 0063

[Jump higher with L]
D0123457 0020
81123458 2400
```

RetroArch `.cht` files work too.

Choose **Open game** on Home, pick that file, then the game. Dropping the file
on Home, or **Open with cheats…** in **Game setup…**, does the same. A launcher
can pass the file instead:

```sh
pinch64 --cheats "/path/to/cheats.txt" "/path/to/game.z64"
```

If the file names its cheats, a list comes between the file and the game. Turn
on the ones you want, then choose the game. A long list shows its first 50
cheats, those that are on before the others, and **Search cheats** finds the
rest. A cheat that Pinch64 can't use stays off and names its line. Codes
without a name are always on.

If you pick the same file twice in a row in this window, the list starts as you
left it. Otherwise it starts as you last played with that file. A file you have
not played with starts as it says itself: named cheats in a text file are on,
and a `.cht` file says for each. Pinch64 remembers what you played with for as
long as the game is in **Recent games**, which holds eight. It goes by name, so
renaming a cheat in the file loses its choice.

With `--cheats` there is no list. The game starts with the cheats you last
played it with, or else as the file has it. If that turns on a cheat that can't
be used, the game doesn't start and the message names the line.

Some cheats act only while you hold the GameShark button, such as "press to
jump higher". Their codes start with 88, 89, A8 or A9. Hold F7 during play, or
Back and the right face button on the first gamepad. It works in frame advance
too, and does nothing for other cheats. [Controls](#controls) says how to
change both.

To change cheats during a game, pause it and choose **Cheats…**. The change
starts when you resume, and **Recent games** remembers it. Turning a cheat off
stops its codes, but what they already changed stays changed. Codes that start
with F0 or F1 act only as a game starts, so they wait for **Restart game…**, as
their cheat says in the list. You can load a state whichever cheats
were on when you saved it; the game goes on with those you have on now. The
menu has no **Cheats…** if the file names none. To play without the file or
with another one, end the game and open it again. Each game's name shows its
cheat file, and **Recent games** lists it apart from the ordinary game.

A cheat can change what the game saves, and turning it off does not undo that.
So a game opened with a cheat file, even with every cheat off, has its own
cartridge save, Controller Paks and Game Boy saves. They start as copies of
your ordinary ones the first time each is needed, and cheats never write the
ordinary files. Later ordinary progress does not reach the copies, even if the
game could not start when they were made. To start again from your ordinary
saves, delete that game's folder in `cheats` in the profile. Its name is the
SHA-256 of the game.

Importing, restoring and creating saves on Home work on ordinary progress
only, so they can't put a save into that folder. They also can't tell that a
copied or older save comes from play with cheats: if you choose one, it
becomes ordinary progress.

To use cheats with a patched game, choose its `.bps` patch when Pinch64 asks
for the game, then the game the patch is for. A launcher can pass both
`--patch` and `--cheats`. Use codes for the patched game, because those
for the original may not work. The copies start from the patched game's own
saves, and **Recent games** lists it with both files, apart from the
game with only one of them.

A cheat with a line that can't be used stays off, and the list names the
line. In codes without a name, such a line starts nothing. The
[cheat reference](../../docs/TESTING.md#cheat-pilot) lists the supported
codes and explains `cartridge` lines, which tie a file to a game version.
Cheats from RetroArch's own memory search don't work. Pinch64 neither finds cheats nor checks that they work: a code for
another version of a game can crash it.

## Choose the hardware

Open **Game setup…** on Home for the next games opened in this window.
**Save as defaults** carries those choices into future runs of this profile,
including games passed on the command line. **Use built-in setup** selects
Auto memory, connections and accessories and turns off pause on disconnect.
Save those choices to make them permanent.

Open a memory, save chip, console region, connection or Pak choice to check
the **Selected** line.
A checkmark stays with the matching option as you move focus. If you
chose a specific card or cartridge, its name or number appears above the
options. Use **Back** to leave the choice unchanged.

In Game setup, use Tab and Shift+Tab to move between actions. Up and Down
scroll the instructions and move focus to Done or Back. While paused, use
Left and Right on the D-pad to move between actions and Up and Down to read, or
to move between cheats.

- **Console memory** on Auto usually supplies the 8 MiB Expansion Pak. A
  homebrew header can declare it unused. Try 4 MiB for a game that needs
  the original console configuration. End and reopen the game to change
  memory. A restart keeps the current hardware.
- An **Auto** connection uses the keyboard on port 1 and assigned gamepads.
  **Connected** keeps the controller present. **Empty** disconnects it and
  its Pak. **Pause on disconnect** applies to a newly disconnected gamepad
  on port 1 when the other three ports are empty in the game.
- An **Auto** accessory uses a
  [known recommendation](../../docs/HARDWARE_RESEARCH.md#controller-accessory-recommendations)
  for that game and port. Without one, a game that has no save on its
  cartridge, or is known not to keep its progress there, gets its own
  Controller Pak on controller 1, so it can save without any setup. Any other
  game gets a Rumble Pak there if it is known to use one, and so do
  controllers 2 to 4. Otherwise it gets
  its own Controller Pak if it is [known to keep
  extras](../../docs/HARDWARE_RESEARCH.md#games-with-a-cartridge-save) such as
  ghosts on one. Every other slot stays empty. States and
  **Continue** points load with or without Rumble Paks in slots 2 to 4. If you already keep extras on a
  numbered card, choose **Controller Pak** to go on with that card.
  **Controller Pak** uses the card matching the port number.
  If Pinch64 says there isn't enough space for this game's Controller Pak,
  free space on the profile drive and open the game again. Leave any card
  files in place. Pinch64 can finish setting up a new card on the next try.
  If the game saves on its cartridge, you can also choose **No accessory** to
  play without the card.
- To feel vibration in a game that has its own Controller Pak, choose
  **Rumble Pak** for controller 1 in Game setup. It then can't save to that Pak. To
  use both, load your progress first, then [swap the Paks during
  play](#change-a-pak-during-play), and swap back before you save.
- [Two exact revisions](../../docs/HARDWARE_RESEARCH.md#special-devices)
  can also use Auto for special hardware. Game 1 gets voice on port 4.
  Game 2 gets a mouse on port 2. Click in the game to capture the pointer
  and press **Esc** to release it. After pause or focus loss click again.
  Games 3 and 4 start with ordinary controllers. Choose a Transfer Pak and
  Game Boy cartridge yourself for cartridge modes. An empty Transfer Pak
  can cause a connector warning in game 4.
  Continue, quick loads and movies use the recorded controller setup on
  the Auto port, including the former empty Transfer Pak in game 3.
  Explicit choices still have to match. A fresh start uses Auto again.
  Rooms keep ordinary controllers for all four games.
- For an **N64 Mouse**, choose **Game setup** on Home and open the
  port’s Pak choices. The mouse replaces that controller and Pak at launch
  for this window only. To move it, choose another accessory or **No accessory**
  there first. The left and right buttons act as A and B. With a manual choice, play captures
  the pointer. **Esc** releases it, even if play stalls. Pause, focus loss
  and ending play release it too. Resume to capture again. If relative
  input is unavailable, try local X11 or Windows. Other ports still work.
  Load states, Continue and watch movies with the mouse on the same port.
  Watching and stepping leave the pointer free. **Practice from here**
  captures it again. Release both buttons before playing. Rooms still
  need controllers.
- For a **Voice Recognition Unit**, choose **Game setup** on Home, then
  the accessory for controller 2, 3 or 4 (usually 4). It replaces that
  controller and its Pak for this window. To move it, clear the old port
  first. Rooms require you to remove it.
  - While playing, press **[** or hold **Back** on controller 1 and tap
    **D-pad Down** to cycle through loaded words and **No match**.
    Japanese words show kana. English sound codes don’t supply a spelling,
    so use the word number. No microphone is used.
  - Hold the game’s own talk button first. Press **]** or use **Back**
    with **D-pad Right**. **Heard** means the unit accepted the choice.
    If it isn’t listening, keep holding talk and try again.
  - Existing speed keys and Back shortcuts take priority. If a conflict
    appears, change the listed binding in Controls. Use the same voice
    port for states, Continue and movie playback. Movies record only
    accepted speech. Wait for the game to read the answer before stopping.
    If the game discards an answer or leaves it unread, the recording
    stops without saving a movie. Your game keeps its progress.
- On Home, choose a **Transfer Pak** for the next game. Choose
  **Transfer Pak, no cartridge**, or **Transfer Pak with a Game Boy
  cartridge…** and pick a `.gb`, `.gbc`, `.cgb` or `.sgb` ROM, or a ZIP
  holding exactly one. A ZIP with several Game Boy ROMs is reported when
  the game starts. Extract the one to use.
  Recent games remember the Pak on each port, including an empty Pak.
  Reopening or choosing **Continue** checks the cartridge before play.
  If the file is missing or has changed, restore it or choose the original
  cartridge at its new location in **Game setup**. Choose a different file
  there to change cartridges. The same ROM shares one save across games,
  and only one session can write it at a time.
  The cartridge's save is `gameboy/<ROM SHA-256>.sav` in the profile, in
  the format BGB, SameBoy and VBA-M use. A Transfer Pak stays inserted
  until the game ends, and **Save as defaults** keeps the port's earlier
  accessory. **Clear port overrides** clears a pending choice.
  To remove a remembered Pak, choose **No Pak** before opening the game. See the [player service](../pinch64-player/README.md#writes-copies-and-recovery)
  for when the save is written.

To save choices for one game, pause it and choose **Game setup…**. If an
unfinished game stays dark, choose **Open paused…** in Game setup on Home
first. The details show the active memory, TV standard and cartridge save.
The buttons below show what you chose for the next launch of that game.

- **Save chip** defaults to **Auto**, which checks the cartridge header.
  If the game expects a chip that Auto misses, choose EEPROM (4 or 16 Kbit),
  SRAM (32 KiB, banked 96 KiB or linear 128 KiB) or FlashRAM (Matsushita or
  MX29L1100). Each manual choice keeps a separate cartridge save. Use
  **Copy saves…** before changing chips. Changing the chip can also change
  which Pak Auto connects.
- **TV region** defaults to **Auto**, which uses the destination in the
  cartridge header. Choose **NTSC**, **PAL** or **PAL-M** if the game checks
  for a different TV standard at startup. The game file stays unchanged.

Choose **Auto** on either row to restore automatic selection for that setting.
End the game and reopen it to apply the choices. **Restart** keeps the running
hardware. A saved point made with different choices may no longer load.

For connections and Paks, **Use profile** clears a game choice. End and
reopen the game to apply changes. Explicit choices made on Home take
priority in this window. **Clear port overrides** discards unsaved port
choices and restores game preferences with the profile as fallback. Memory
and pause on disconnect stay as set.

If a game's saved connections and Paks are damaged, or a newer version of
Pinch64 saved them, they can't be changed. The game may also not start, because the choices could
name another card than the one it would get. Then choose the Pak for that
controller in **Game setup…** on Home and open the game. Pause it, open **Game
setup…** and choose **Repair this game's setup…**, which asks first. The game
then follows the profile from its next launch, and you can save choices for it
again. If it used a Controller Pak, choose that card again, or the game may not
find its progress. Choose **Auto** for the game's own card, or **Controller
Pak** for the card with the same number as its controller. For another one,
[insert that card](#change-a-pak-during-play) and save the choice. The old file
stays in the profile under a name that ends in `unusable`, with a number if
there is an earlier one. Saves and cards stay as they are. A newer version
doesn't look for the file there, so update Pinch64 instead if you want to keep
the choices.

Use **Open paused…** on Home in Game setup to inspect the hardware before
the game runs. **Open buffered…** starts paused and skips the EEPROM
programming delay for this session. Use it for homebrew that needs
consecutive EEPROM writes. It uses the same save file. Choose **Copy saves…**
before resuming to keep the earlier version.

## Change a Pak during play

Pause and open **Paks…**. Choose a connected controller. A Controller Pak
stores game notes. You can check its free blocks, free note slots and the
game code and size of each note. **Next note** steps through the directory.

1. Remove the current Pak. If the game has started, resume to let it detect
   removal, then pause and return to **Paks…**.
2. Insert the new Pak. Each card can be in only one controller at a time.
   If you see **Resume until idle**, use it to run briefly and pause again.
   Check the slot, then request the change again.
3. Resume to use the Pak. A swap lasts for this session. To keep a different
   numbered card for the next launch of this game, save that choice separately
   from the Pak screen.

A game can overwrite a note or format an unrecognized card. If the player
blocks Resume, read **Review card warning…**. Use Up and Down to read a
long warning and Left and Right on the D-pad to change actions. Choose
**Stay paused** to decide later. You can copy the saves or
remove the affected card before resuming. Only accept the risk if you are
prepared to lose those saves.

## Record a solo input movie

Pause, open **Game progress…**, choose **Restart and record…** and confirm.
Unsaved play is lost just as with a restart. **Recording movie** appears
above the game, including in fullscreen. Choose **Resume** to play.
Recording starts off and never carries over to another game.

Choose **Stop recording** on the same page to save. The player also stops
before loading or undoing a state, continuing an earlier game, rewinding,
changing a Pak, restarting or ending play. It stops after 18,000 requests
(about five minutes at 60 fields per second). A request can finish without
a field. A halt leaves the last completed request as the end. If you never
resume, there is no movie. Recording can slow play.

Game saves still go to your profile. The numbered folder under `movies`
in that profile holds `input.movie` and separate copies of the starting
save and cards, if any. **Keep these copies private.** They can remain
even if recording fails or you stop before playing. Check for the saved
message before closing. If the player cannot confirm a write, check the
folder. A complete file may already exist. A crash can lose the recording.

Open without cheats, turn off Wider 3D view and use an
image with original boot code. Rooms cannot record. See the
[verification instructions](../pinch64-player/README.md#verify-a-solo-movie)
for replay with a separate copy of the starting media.

## Watch a solo input movie

Open the same game with the same engine, memory, Paks and rendering
resolution. For each Transfer Pak, select the same Game Boy game on Home
or leave the Pak empty as recorded. Keep any `portN.sav` files in the
movie folder. Watching leaves your Game Boy saves and clocks alone.
Pause and choose **Game progress…** then **Watch movie…**.
**Play movie 3**, for example, reads `movies/3/input.movie` in your profile.
**Next movie** cycles through the other numbered folders. Keep each movie
together with its starting save and cards. Use the same core version.
If timing differs, use the engine and Pinch64 version that recorded the
movie. Changing engines alone cannot restore an older Fast timing version.

**Playing movie** appears above the game. The movie starts from boot at
normal speed. Only its recorded controls reach the game. **Requests checked**
counts matching requests out of the whole movie. One request runs to the
next video field or the time limit with blank video. It can finish without
a new picture.

Use the same shortcuts as in play, including your reassignments.

- **Frame advance** (F9) holds the movie. Press again for one request at
  a time. On gamepad 1, use Back with your assigned Frame advance button.
- **Fast forward** (hold Tab or toggle with Shift+Tab) uses your speed
  limit. On gamepad 1, hold Back and the right trigger by default. The
  actual speed depends on how quickly your computer checks each request.
  Both fast-forward and stepping are silent, even with fast-forward sound on.

Pause with Escape or your controller, then choose **Resume movie** to
return to normal speed or **Stop movie** to leave.
Stopping or finishing leaves your original game paused where you left it.
The movie uses its own copies of saves and cards and discards changes.

The result says whether every request matched the recording or which
request first differed. Requests start at zero and include steps that
didn’t draw a picture. The comparison covers game state, new pictures
and game sound before the player adjusts the picture or volume.

### Practice from a movie

Pause after at least one checked request, before the movie ends. Choose
**Practice from here** and release the keys, buttons and sticks before
playing. Use live buttons and sticks. Toggle and repeat buttons act as
ordinary buttons, and voice answers are unavailable.
Practice is silent and offline. Nothing you do here is saved. Quick saves,
slots, rewind, cheats, recording and rooms are unavailable. The checked
request count stays at your starting point.

Pause again to **Resume practice**, **Try again** from that same point,
**Return to movie** to watch the original inputs from there, or **Stop
movie** to leave. If practice fails, retry or resume the paused movie.
A difference during verification ends playback and shows the first
differing request. You cannot practice from that result.

## Manage progress

Open **Game progress…** while paused. **Save state** keeps the exact point you
are at, and **Load state** returns to it, also after you ended the game or
closed Pinch64. Each game has five slots for states. **State slot** shows the
current one and when its state was saved, and choosing it goes on to the next
slot. F3 does that during play and on the pause menu's first page, and
Shift+F3 goes back to the previous slot. A notice names the slot. Saving and loading use the current slot. If a state
couldn't be written, the row says that it lasts only until you end the game.

Beside the page's title is a picture of the game as the window showed it when the
state was saved, and **Replace state…** shows the one you'd replace. A state has
no picture if an older version of Pinch64 saved it, or if the window showed no
picture of the game, as right after **Restart game…**. The picture is smaller in a low window. A window less than about 600 pixels
high, or more with large text, has no room for it, and neither does one less
than about 470 pixels wide.

If **Restart game…** says to let a Controller Pak save finish, choose
**Back to pause menu** and **Resume**. Give the game time to finish saving
before you try again. Waiting on the pause menu won't advance the save.
Ending the game or closing the window can still interrupt it.

A game opens at the slot saved last, going by the dates of the files.
If an update leaves you unable to [load that state](#states-from-another-version), the slot stays selected.
To keep the old state, choose **State slot** until you find an **Empty**
slot, then choose **Save state**. If all five are full, save in the game
until you're ready to replace a state.

Press F2 to quick save during play or on the pause menu's first page, and F1
to quick load, as in DuckStation. A quick save replaces the state in the
current slot without asking unless the state is protected. The game keeps
running. To undo a replacement, pause and choose **Undo save state** in
**Game progress…**. A quick load from
play pauses briefly, loads and continues. With **Pause on disconnect** on, if
gamepad 1 disconnects during that load, the game stays paused instead. "State
saved in slot 1" or "State loaded from slot 1", with the slot used, shows over
the game. With Orca on Linux, each quick save, quick load and screenshot
result is spoken once, and a quick save or load from the pause menu keeps
focus on the same row. If a load is refused, the game stays paused on **Game
progress…** with the reason, which a screen reader also hears on the focused
**Back to pause menu**. During frame advance, or while the game runs only
until a Pak change, pause first: the quick keys show "Couldn’t save a state
now" or "Couldn’t load a state now". The game's controls, speed and rumble
stay live during a quick save, and a Back tap or Esc during the brief capture
is not taken. On the gamepad, a quick save while holding Back with a trigger
keeps that speed.

**Continue where you left off** on the pause menu goes back to the point where
you ended this game last, or closed the window, and plays on from there. A
notice at the start says when there is one. Pinch64 keeps that point by itself,
apart from the slots, for the eight games you ended last, and for each game you
opened with a cheat file. The games folder shows a picture of it, except for
games opened with a cheat file or a patch.

If you quit in the first minute of emulated time, Pinch64 keeps the earlier
point. Continuing or loading a state restores the elapsed time in the game.
If the game has already run for a minute, even a short visit can replace
the point when you quit.

If Pinch64 can't write the point, such as on a full drive, **End game**,
**Switch games…** and closing the window leave the game open and ask. **Cancel**
stays in the game, so that you can make room and end it again. **End game
anyway** or **Close anyway** ends it without a new point. Saves from inside the
game are already written by then.

**Continue where you left off** appears only when the point can load. An update
that changes what a state holds, changed saves or different Paks or cards can
prevent this. If the only change is a Rumble Pak or Controller Pak where
controller 1 had none, it still appears, also as **Continue** on Home, and the
player asks you to [remove the Pak](#change-a-pak-during-play) first. Put the
Pak back after you continue. Pinch64 keeps no new point if the game stopped by
itself, ended during a save, or ended with saves that couldn't be written.
**Undo load state** also takes a continue back.

To have every game do this when it opens, set **When a game opens** under
**Starting and pausing…** in the pause menu, or in **Settings…** on Home, to
**Continue where you left off**. It is **Start from the beginning** by default. The choice is saved in the profile and
applies to games opened from Home, the games folder, a file chooser, a dropped
file or the command line, also with a patch or cheats. **Open paused…**, **Open
buffered…** and games with another player always start as before.

**When this game opens**, the next row on that page, is for the open game
alone. It is **Like every game** by default. **Continue where you left off** and
**Start from the beginning** hold for this game whatever you choose for every
game, also with its cheats. A patched game has its own choice.

If the game's own choice is damaged or from a newer version of Pinch64, the game
opens like every game. That page of the pause menu says so, and the row resets
it, so that you can choose again. The file stays in the profile folder under a name that ends in
`unusable`, with a number if there is an earlier one. A newer version doesn't
look for it there either. If Pinch64 can't open the file at all, check the
profile folder, then end the game and open it again.

- A game that has no such point plays from its beginning.
- If the point can't be used, such as when your save has changed, the game waits
  at its beginning and the pause menu says why. **Resume** plays from your save.
- On Home, the button beside a game that continues says **Start over**, which plays
  it from its beginning with your save. **Restart game…** in **Game progress…**
  does the same for an open game.
- If the game or Pinch64 stops within ten seconds of emulated time after it went
  on this way, the game waits at its beginning the next time. It also waits there
  if Pinch64 can't write to the profile folder to keep track of that. Choose
  **Resume** to play from your save, or **Continue where you left off** to go
  back there.

To change to another game, choose **Switch games…** in the pause menu. It lists
your other recent games, with a picture of the selected one, and says whether it
plays on where you left off or starts from its beginning. Pinch64 first checks
the selected game and any offered point while the current game stays paused.
The point must decode for the selected game, including its Fast timing
version, and fit the destination's next-launch Pak and card choices;
a point that needs different accessories is not a switch destination.
**Back** cancels the check. If the files or point cannot be used, choose again;
the current game is still open. Opening the other game checks its media,
hardware and state again, including the checked image and selected cheat
codes. If something changes after End game, the old game can be reopened
from Home, if its point was retained. An archive with several unknown games still asks which one to open
after End game. The open game ends as with **End game**, so you
can also switch back later. A line at the
top says whether you can continue it later. You can't in the first minute of
play, during a save or with a Game Boy cartridge that has a timer. If its
progress can't be written, or you cancel a question about the end, you stay in
the game. If something else needs your attention, such as a save state that
couldn't be written, Home says so instead of opening the other game. The row
isn't there without another recent game, with another player, after **Open
paused…** or **Open buffered…**, or when a launcher started Pinch64 with
`--exit-after-game`.

On the first gamepad, holding Back and pressing up on the D-pad during play
switches straight to the first game in that list whose file is there. The game
pauses on **Switch games…** instead, so that you can decide, if you couldn't
continue it later, if none of the listed files is there, or if finding them takes
more than five seconds. A key, a click or a gamepad button before then also
leaves the choice to you.

To go on in your last game as soon as you start Pinch64, set **When Pinch64
starts** under **Starting and pausing…** in the pause menu, or in **Settings…**
on Home, to **Continue in your last game**. It is **Show Home** by default. Pinch64 then does what **Continue**
beside the first recent game does, without your asking.

- Home shows instead if that game has no such point, isn't where it was, or takes
  more than five seconds to find. A key or a click before then also stays on
  Home.
- A game on the command line, or one that you open with Pinch64 from your
  desktop, always comes first.
- Only one window does this at a time. A second one shows Home.
- If the game or Pinch64 stops before the game has played for ten seconds
  without a pause, the next start shows Home and says why. Choose the game there
  to play it. Once a game has played that long, or you turn the setting off and
  on again, Pinch64 opens the last game by itself again.

Loaded a state by mistake? **Undo load state** in **Game progress…** returns
to where you were just before the last load, and **Redo load state** then
takes that back. Only the last load can be undone. It uses none of the slots,
and ends with the game or with **Restart game…**. It is refused like a load
if you have saved in the game since.

Saved a state by mistake? **Undo save state** in **Game progress…** gives the
current slot back the state that its last save replaced, with its picture and
the time it was saved. The game stays where it is. To go there,
choose **Load state**, unless you have saved in the game since. **Redo save
state** then puts the newer state back. Each slot
keeps one earlier state, also after you end the game, until you save another
point there. Two saves by mistake in a row replace it, but saving the same
paused point twice doesn't. Neither does saving over a damaged state. If another window changed the slot in the
meantime, Pinch64 says so and changes nothing until you ask again. If the last
state couldn't be written, there is nothing to undo: the earlier one is still
in its file, and the slot has it the next time you open the game. Replacing a
state that couldn't be written loses it. The game opens at the slot with the
newest date, which can be another one after an undo.

To keep a state, pause and choose **Protect this state** in **Game progress…**.
The slot then shows **Protected**, and nothing replaces its state: **Replace
state…** is off, a quick save says that the slot is protected, and undoing a
save there isn't offered. This also holds in other windows and after a restart.
To use the slot again, choose **Stop protecting this state**. Protection
belongs to that state, not to the slot, and doesn't make it load where it
otherwise couldn't. If another window changed the slot in the
meantime, neither choice does anything while this window still has a state of
its own there, which can be the only copy. To keep it, load it and save it in
another slot. The other state shows once you open the game again. The choices are in a small text file beside the states. If
Pinch64 can't read that file, it protects every state of the game until you
stop protecting one, and then the others stay protected. Pinch64 versions
before this one don't know about protection.

To name a state, choose **Name this state…** there, type up to 40 characters
(an emoji can count as several) and press Enter or choose **Save name**. With
a gamepad, press the field for a keyboard on the screen. The slot then shows
the name. An empty name takes it away, and Escape leaves it as it was. A name
belongs to its state like protection does: a new state has none, and undoing a
save brings the earlier one back. The names are in another text file beside
the states. If Pinch64 can't read that file, the states only lose their names.
It doesn't change a file from a newer version. A diagnostics report never has
them.

Save in the game too for progress you want to keep, because a state [may not
load after an update](#states-from-another-version). A load can also be refused if it would overwrite
newer progress, so after you save in the game, save a new state. To load a
state, use the same voice unit, mouse, cards, Paks and Game Boy cartridges on the same
controllers, the same console memory, save chip and region, and **Open
buffered…** if you used it. If
controller 1 had no Pak at that point, [remove its
Pak](#change-a-pak-during-play), load again and then put it back. A refused
state stays in its slot until you save another one there. A game opened with a cheat file has its own states. For games with a cartridge clock,
loading a state from this session rewinds the clock too, and the player tries
to save that clock time when you end the session. After a state from an
earlier session, or one that **Undo save state** brought back, the clock keeps its current time.

States are files of about 6 to 13 MB in the profile's `states` folder, or in
the game's folder in `cheats`, named by the SHA-256 of the game, with the slot
number after it from slot 2 on, `-replaced` for the one that a save replaced, or
`-end` for where the game ended last. A state's picture is a small `.png` of
up to about 200 KB with the same name. You can delete them while the game isn't open.
Do not load one from somebody else: a changed file can crash Pinch64. If a
state can't be written, Pinch64 says so and it lasts until you end the game.
Closing the window in the first moment after saving leaves no time to say so,
and neither does ending a game started with `--exit-after-game`.

### States from another version

A state holds the whole console. It loads in another version of Pinch64 only if
that version stores the console in the same way, which many updates leave alone.
Pinch64 then says that another version saved the state. The emulated console may have
changed in between, so if the game goes wrong, choose **Undo load state** and go
on from the game's own save. If a version stores the console differently, it
refuses the state and your current game stays as it is. No version promises to
load older states, so before you update, save in the game too. Versions up to
Preview 16 load only states of the same emulation core, and later ones don't
load theirs.

### Save problems

If the pause menu says **Check saves**, choose **Review save problem…**.
Read the file names and advice for each problem. Use Up and Down to
scroll. Choose **Back** to return to the pause menu. Keep a separate
copy of any files changed by another program.

If the drive filled before Pinch64 could replace a save, free space on
that drive. During solo play Pinch64 waits a second before trying that
file again. **Retry save and end** tries immediately with your latest
progress.

**End session…** warns about an unfinished cartridge write. Confirming
discards that write. A game can also pause between parts of one save,
even when **Retry save and end** is available. If the game was saving or
you're unsure, choose **Resume** if available, let it finish and pause again.
If the save problem remains, choose **Retry save and end**. If ending
still fails, check **Game progress…** for a way to keep a copy.

**Check clock** means only the cartridge clock is affected. Choose
**Cartridge clock problem…** for details. You can keep playing or end
the game. Pinch64 retries unsaved clock settings during play. Ending
normally also tries to save the time. You may lose clock changes since
the last successful write. Copies omit the clock.
**Copy saves and end…** skips the normal attempt to save the time.

**Copy saves…** copies the current N64 cartridge save and mounted cards to
a new folder. Only completed writes are included, so a copy made while
the game is saving may be incomplete. Check the result before relying on
it. If another window changed the profile, keep both versions.

After a failed attempt to end, **Copy saves and end…** can end the session
after a successful copy. **Ending while the cartridge is still saving loses
the unfinished write.** The copy keeps completed writes and leaves the
profile files unchanged, except Game Boy saves. Those are not copied: a
Transfer Pak cartridge's save is written to the profile before the copy,
and the option is not offered while one of them cannot be written.
Reopening the game uses the profile files. After a transfer between the
Game Boy and N64 cartridges, the profile then holds only the Game Boy
half: restore the copy's cartridge save to keep the transfer whole.

| Export destination | Card data |
| --- | --- |
| Mupen64Plus or RMG | Installed cards share one `.mpk` file |
| Project64 | Each installed card has a separate `.mpk` file |
| RetroArch with Mupen64Plus-Next or ParaLLEl-N64 | Cartridge and card data share a single `.srm` |

To bring progress into the profile, open **Game setup…** on Home.

- **Import cartridge save…** asks for the save, then the matching game.
  Choosing the game or archive entry **creates a missing save immediately**.
  If a save exists, review the selected copy and destination before replacing
  it. Cancel if either is wrong. For a game you play with a patch, choose its
  `.bps` patch instead of the game, then the game the patch is for. The save
  goes to the patched game, and the original's save stays as it was.
- **Controller Pak files…** lets you create a blank numbered card or import
  a 32 KiB card, Mupen64Plus `.mpk` or RetroArch `.srm` into free slots.
  Check the receipt for the destination of each card. If a card is missing,
  its history can still reserve its slot.
- **Restore previous card…** replaces a whole card. Choose a `.raw` from
  this profile's `.mpk.previous` history or a `.mpk` from a copy with its
  `complete.sha256`. Check the original slot and both paths. Several games
  may share the same card. It does not take a card that **Copy progress…** made
  in a game with another player; import that one with **Controller Pak files…**.

## Report a problem

Choose **Diagnostics…** from Home or the pause menu. Use Tab to move
between the read-only report and the two buttons. With a button focused,
Up and Down scroll a long notice or error message. Move focus to the
report to read its contents with the arrow keys.

Choose **Save report…** (**Save…** when space is tight) and give the file
a new name ending in `.json`. Pinch64 saves the bytes you reviewed. It
refuses to replace an existing file. With a gamepad you choose only the folder,
and Pinch64 names the file `Pinch64-report.json`, or adds a number if that name
is taken. Review the file before sharing it.

Include the game revision, what you did, what you expected and what happened.
Keep games, personal saves and local paths private. For the meanings of
individual measurements, see the
[report reference](../pinch64-player/README.md#reading-a-desktop-report).

If you see **No sound**, check the system’s default playback device. Once the
desktop services start, the player keeps trying to open the device while the
game is running or paused. When the warning clears, resume the game to check
what you hear.

For startup and display help, see the
[downloaded player instructions](../../tools/package/PLAYER.md).
