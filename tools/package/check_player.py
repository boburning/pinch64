#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check a Slint player archive and optionally boot its Linux binary under Xvfb."""

import argparse
import hashlib
import json
import os
import re
import shutil
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile
from contextlib import closing
from pathlib import Path, PurePosixPath

sys.path.insert(0, str(Path(__file__).resolve().parent))
import appimage  # noqa: E402
from check_libretro import IPL3, SAVED, boot_image  # noqa: E402

REQUIRED = (
    "LICENSE", "COPYING.md", "THIRD_PARTY.md", "PLAYER.md", "SBOM.cdx.json",
    "licenses/rust-std/COPYRIGHT-library.html",
    "licenses/SDL/LICENSE.txt", "licenses/SDL/src/video/yuv2rgb/LICENSE",
    "licenses/SDL/src/hidapi/AUTHORS.txt", "licenses/SDL/src/hidapi/LICENSE.txt",
    "licenses/SDL/src/hidapi/LICENSE-gpl3.txt",
    "licenses/native/Fluent-MIT.txt", "licenses/native/apache-2.0.txt",
    "licenses/native/Flutter-BSD-3-Clause.txt",
    "licenses/option-ext-0.2.0/LICENSE.txt", "licenses/taffy-0.15.1/taffy-MIT.txt",
)
WINDOWS_RUNTIME = (
    "vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll",
    "licenses/clipboard-win-5.5.0/clipboard-win-BSL-1.0.txt",
)
LINUX_RUNTIME = ("licenses/native/Cantarell-OFL-1.1.txt",)


class Failure(Exception):
    pass


def image_members(package):
    """Inspect the image on disk without running the runtime or following links."""
    with package.open("rb") as stream:
        head = stream.read(appimage.RUNTIME_LIMIT)
    try:
        offset = appimage.elf_size(head)
    except appimage.Failure as error:
        raise Failure(str(error)) from None
    if offset >= len(head):
        raise Failure("Missing image or oversized runtime")
    links = {"AppRun": "bin/pinch64", ".DirIcon": "pinch64.svg"}
    extras = {
        "pinch64.desktop", "pinch64.svg",
        *(f"licenses/AppImage-runtime/{name}" for name in (
            "README.md", "RUNTIME.cdx.json", "type2-runtime.LICENSE", *appimage.RECORDS,
            *(f"{component}.{text}" for _, _, component, _, _, text in appimage.SOURCES.values()),
        )),
    }
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory) / "image"
        subprocess.run(
            ["unsquashfs", "-q", "-no-progress", "-no-xattrs", "-strict-errors",
             "-o", str(offset), "-d", root, package],
            check=True, stdout=subprocess.DEVNULL,
        )
        for path in root.rglob("*"):
            name = path.relative_to(root).as_posix()
            mode = path.lstat().st_mode
            if name in links:
                if not stat.S_ISLNK(mode) or os.readlink(path) != links.pop(name):
                    raise Failure(f"Incorrect AppImage link {name}")
            elif stat.S_ISDIR(mode):
                continue
            elif not stat.S_ISREG(mode):
                raise Failure(f"Unexpected AppImage entry {name}")
            elif name in extras:
                if not path.stat().st_size:
                    raise Failure(f"Empty AppImage entry {name}")
                if name == "licenses/AppImage-runtime/runtime.json":
                    built = json.loads(path.read_bytes())
                    if not isinstance(built, dict) or built.get("sha256") != hashlib.sha256(head[:offset]).hexdigest():
                        raise Failure("AppImage runtime differs from its build record")
                extras.remove(name)
            else:
                yield name, bool(mode & stat.S_IXUSR), path.read_bytes()
        if links or extras:
            raise Failure("AppImage lacks " + ", ".join(sorted(set(links) | extras)))


def members(package, windows):
    """Only regular files are installed. Keep paths relative on either host."""
    if package.suffix == ".AppImage":
        yield from image_members(package)
    elif windows:
        with zipfile.ZipFile(package) as archive:
            for entry in archive.infolist():
                mode = entry.external_attr >> 16
                if entry.is_dir() or stat.S_IFMT(mode) not in (0, stat.S_IFREG):
                    raise Failure("Expected regular files in the Windows archive")
                # On Windows ZipInfo replaces backslashes in .filename.
                # Validate the exact archived spelling on every host.
                yield entry.orig_filename, False, archive.read(entry)
    else:
        with tarfile.open(package, mode="r:gz") as archive:
            for entry in archive:
                if not entry.isfile():
                    raise Failure("Expected regular files in the Linux archive")
                yield entry.name, bool(entry.mode & stat.S_IXUSR), archive.extractfile(entry).read()


def check_package(package, destination):
    windows = package.name.endswith(".zip")
    image = package.suffix == ".AppImage"
    if image:
        # Verify and boot the same private copy, including the mount runtime.
        destination.mkdir(parents=True)
        with package.open("rb") as source:
            package = destination / "Pinch64.AppImage"
            with package.open("xb") as output:
                shutil.copyfileobj(source, output)
    elif not windows and not package.name.endswith(".tar.gz"):
        raise Failure("Expected a .zip, .tar.gz or .AppImage file")
    binary = "pinch64.exe" if windows else "bin/pinch64"
    seen = set()
    inventory = {}
    manifest = None
    for name, executable, data in members(package, windows):
        path = PurePosixPath(name)
        if (not path.parts or path.is_absolute() or str(path) != name
                or ".." in path.parts or "\\" in name or ":" in name
                or name.casefold() in seen):
            raise Failure(f"Unexpected or duplicate member {name}")
        seen.add(name.casefold())
        if name == "MANIFEST.json":
            manifest = json.loads(data)
            if not image:
                destination.mkdir(parents=True, exist_ok=True)
                (destination / name).write_bytes(data)
            continue
        entry = {"sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}
        if not windows:
            entry["executable"] = executable
        inventory[name] = entry
        if image:
            continue
        out = destination / path
        out.parent.mkdir(parents=True, exist_ok=True)
        with out.open("xb") as f:
            f.write(data)
        if executable:
            out.chmod(0o755)
    if not isinstance(manifest, dict) or manifest.get("format") != "pinch64-player-candidate/v1":
        raise Failure("Missing player manifest or unsupported format")
    target = "x86_64-pc-windows-msvc" if windows else "x86_64-unknown-linux-gnu"
    if manifest.get("target") != target:
        raise Failure("Unexpected player target")
    if manifest.get("cpu") != "reference" or manifest.get("native_rsp_default") is not True:
        raise Failure("Incorrect player engines")
    if manifest.get("player") != binary or manifest.get("license") != "GPL-3.0-only":
        raise Failure("Unexpected player path or license")
    version = manifest.get("slint")
    if not isinstance(version, str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise Failure("Missing or invalid Slint version")
    if manifest.get("missing_license_texts") != []:
        raise Failure("Missing license texts or license result")
    if manifest.get("files") != inventory:
        raise Failure("Archive contents differ from the player manifest")
    slint_license = f"licenses/slint-{version}/GPL-3.0-only.txt"
    required = (*REQUIRED, slint_license, binary, *(WINDOWS_RUNTIME if windows else LINUX_RUNTIME))
    for name in required:
        if not inventory.get(name, {}).get("size"):
            raise Failure(f"Missing or empty {name}")
    if not windows and not inventory[binary]["executable"]:
        raise Failure("The Linux player must be executable")
    if image:
        package.chmod(0o755)
        return package
    return destination / binary


def red_fraction(pixels, width, height, little_endian):
    """Sample every fourth row of an Xvfb true-color window in memory."""
    if not width or not height or len(pixels) != 4 * width * height:
        raise Failure("Unexpected format for the player window")
    r, g, b = (2, 1, 0) if little_endian else (1, 2, 3)
    red = 0
    for y in range(0, height, 4):
        for i in range(4 * y * width, 4 * (y + 1) * width, 4):
            red += pixels[i + r] >= 224 and pixels[i + g] <= 32 and pixels[i + b] <= 32
    return red / (width * ((height + 3) // 4))


def wait_for_picture(session, player, save, expected, timeout):
    """Look only at the child's window, on a private Xvfb screen without a WM."""
    from Xlib import X, Xatom, error

    pid = session.intern_atom("_NET_WM_PID")
    root = session.screen().root
    order = session.display.info.image_byte_order
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if player.poll() is not None:
            raise Failure(f"Player exited early with {player.returncode}")
        if save.is_file() and save.read_bytes() == expected:
            for window in root.query_tree().children:
                try:
                    prop = window.get_full_property(pid, Xatom.CARDINAL)
                    if (not prop or list(prop.value) != [player.pid]
                            or window.get_attributes().map_state != X.IsViewable):
                        continue
                    bounds = window.get_geometry()
                    if not any(f.depth == bounds.depth and f.bits_per_pixel == 32
                               for f in session.display.info.pixmap_formats):
                        raise Failure("Use a 24-bit Xvfb screen")
                    image = window.get_image(0, 0, bounds.width, bounds.height, X.ZPixmap, 0xFFFFFFFF)
                    red = red_fraction(image.data, bounds.width, bounds.height, order == X.LSBFirst)
                    if red > 0.2:
                        return window, red
                except (error.BadWindow, error.BadDrawable):
                    continue
        time.sleep(0.25)
    if not save.is_file() or save.read_bytes() != expected:
        raise Failure("Did not find the expected 32 KiB SRAM")
    raise Failure("Did not find the guest picture in the player window")


def check_renderer(output):
    """Check Slint's own renderer identification, including startup fallback."""
    records = [line for line in output.splitlines() if line.startswith(b"Slint: Build config: ")]
    if not records or any(not line.endswith(b"; Backend: software") for line in records):
        raise Failure("Did not observe the Slint software renderer")


def check_engine(output, chosen):
    """Check that the game ran on the engine that PINCH64_ENGINE or the player chose."""
    fast = b"The game now runs on the Fast engine" in output.splitlines()
    if chosen not in ("accurate", "fast") or fast != (chosen == "fast"):
        raise Failure(f"The game did not run on the {chosen} engine")


def player_env():
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("SLINT_", "PINCH64_", "SDL_", "WGPU_", "LD_", "WAYLAND_",
                                  "APPIMAGE", "APPDIR", "FUSERMOUNT_PROG"))}
    if engine := os.environ.get("PINCH64_ENGINE"):
        env["PINCH64_ENGINE"] = engine
    env.update(SDL_AUDIO_DRIVER="dummy", SLINT_BACKEND="winit-software",
               SLINT_DEBUG_PERFORMANCE="refresh_lazy,console")
    return env


def guest(folder, name):
    """Write the public guest; return it with its save path and expected SRAM."""
    rom = folder / name
    content = boot_image(IPL3.read_bytes())
    rom.write_bytes(content)
    save = Path("saves") / (hashlib.sha256(content).hexdigest() + ".sav")
    return rom, save, SAVED.to_bytes(4, "big") + b"\xff" * (32768 - 4)


def close_window(session, window):
    from Xlib import X, protocol

    close = session.intern_atom("WM_DELETE_WINDOW")
    if close not in window.get_wm_protocols():
        raise Failure("The player does not support window close")
    window.send_event(protocol.event.ClientMessage(
        window=window, client_type=session.intern_atom("WM_PROTOCOLS"),
        data=(32, [close, X.CurrentTime, 0, 0, 0]),
    ))
    session.sync()


def boot(binary, directory, session, timeout=120):
    """Boot the public guest and let the player finish a normal window close."""
    rom, save, expected = guest(directory, "boot.z64")
    profile = directory / "profile"
    save = profile / save
    env = player_env()
    with (directory / "boot.log").open("xb") as log:
        player = subprocess.Popen(
            [binary, "--profile", profile, rom], cwd=directory, env=env,
            stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
        )
        try:
            window, red = wait_for_picture(session, player, save, expected, timeout)
            if binary.suffix == ".AppImage":
                executable = Path(f"/proc/{player.pid}/exe").readlink()
                if executable.parts[-2:] != ("bin", "pinch64") or not executable.parent.parent.is_mount():
                    raise Failure("The player did not run from a mounted AppImage")
                print("Observed the player running from the mounted AppImage")
            close_window(session, window)
            if player.wait(timeout=30) != 0:
                raise Failure(f"Player closed with {player.returncode}")
            if save.read_bytes() != expected:
                raise Failure("Progress changed on close")
            check_renderer((directory / "boot.log").read_bytes())
            print("Observed the Slint software renderer")
            engine = env.get("PINCH64_ENGINE", "fast")
            check_engine((directory / "boot.log").read_bytes(), engine)
            print(f"Observed the {engine} engine")
            return red
        finally:
            if player.poll() is None:
                player.kill()
                player.wait()


def press(session, keys):
    from Xlib import X, XK
    from Xlib.ext import xtest

    for name in keys:
        code = session.keysym_to_keycode(XK.string_to_keysym(name))
        for event in (X.KeyPress, X.KeyRelease):
            xtest.fake_input(session, event, code)
            session.sync()
            time.sleep(0.15)
        time.sleep(0.3)


def player_window(session, player, timeout):
    from Xlib import X, Xatom, error

    pid = session.intern_atom("_NET_WM_PID")
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if player.poll() is not None:
            raise Failure(f"Player exited early with {player.returncode}")
        for window in session.screen().root.query_tree().children:
            try:
                prop = window.get_full_property(pid, Xatom.CARDINAL)
                if (prop and list(prop.value) == [player.pid]
                        and window.get_attributes().map_state == X.IsViewable):
                    return window
            except error.BadWindow:
                continue
        time.sleep(0.25)
    raise Failure("The player window did not appear")


def launch(binary, directory, session, timeout=120):
    """Start the player as a launcher would, with --exit-after-game.

    A game in a path with spaces and non-ASCII names runs until End game
    is chosen from the pause menu, or the window closes during play, and
    the player then exits with 0. A missing game keeps the window and its
    message until the window closes, then exits with 3.
    """
    from Xlib import X

    folder = directory / "Spiele und ゲーム"
    folder.mkdir()
    rom, save, expected = guest(folder, "boot game ü.z64")
    profile = directory / "launcher profile"
    save = profile / save
    env = player_env()
    # Without a window manager, --fullscreen only has to keep the route working.
    cases = (("end", ["--fullscreen", rom], 0), ("close", [rom], 0),
             ("missing", [folder / "missing.z64"], 3))
    for case, game, status in cases:
        with (directory / "launch.log").open("ab") as log:
            player = subprocess.Popen(
                [binary, "--profile", profile, "--exit-after-game", *game], cwd=directory,
                env=env, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
            )
        try:
            if case == "end":
                window, _ = wait_for_picture(session, player, save, expected, timeout)
                session.set_input_focus(window, X.RevertToParent, X.CurrentTime)
                session.sync()
                time.sleep(0.5)
                press(session, ["Escape"])
                # Let the pause menu open, then Tab past Fullscreen to End game.
                time.sleep(1.5)
                press(session, ["Tab", "Tab", "Return"])
            elif case == "close":
                window, _ = wait_for_picture(session, player, save, expected, timeout)
                close_window(session, window)
            else:
                window = player_window(session, player, timeout)
                time.sleep(2)
                if player.poll() is not None:
                    raise Failure("The player left without showing why the game failed")
                close_window(session, window)
            try:
                player.wait(timeout=30)
            except subprocess.TimeoutExpired:
                raise Failure(f"The launched player did not exit ({case})") from None
            if player.returncode != status:
                raise Failure(f"A launched game ended with {player.returncode}, not {status} ({case})")
            if case != "missing" and save.read_bytes() != expected:
                raise Failure(f"Progress changed when the launched game ended ({case})")
        finally:
            if player.poll() is None:
                player.kill()
                player.wait()


def portable(binary, directory, session, timeout=120):
    """Move a portable copy with its game, then resume that game from Home.

    The guest writes the first word of its save and leaves the rest. After the
    move, the other bytes tell the save that came along from a new one.
    """
    from Xlib import X

    folder = directory / "Tragbar é"
    archive = binary.parent.name == "bin" and (binary.parent.parent / "MANIFEST.json").is_file()
    if archive:
        # The player knows the top of an archive by its manifest.
        shutil.copytree(binary.parent.parent, folder)
    else:
        folder.mkdir()
        shutil.copy2(binary, folder)
    program = Path("bin", binary.name) if archive else Path(binary.name)
    (folder / "pinch64-portable.txt").touch()
    (folder / "games").mkdir()
    rom, save, expected = guest(folder / "games", "moved game.z64")
    save = Path("Pinch64-profile") / save
    elsewhere = directory / "ordinary"
    ordinary = elsewhere / "data" / "Pinch64"
    log_path = directory / "portable.log"
    env = player_env() | {"HOME": str(elsewhere), "XDG_DATA_HOME": str(elsewhere / "data")}
    moved = directory / "new place" / "umbenannt ü"
    moved.parent.mkdir()
    for step in ("play", "resume"):
        with log_path.open("ab") as log:
            player = subprocess.Popen(
                [folder / program, *([rom] if step == "play" else [])], cwd=directory,
                env=env, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
            )
        try:
            if step == "resume":
                window = player_window(session, player, timeout)
                time.sleep(2)
                session.set_input_focus(window, X.RevertToParent, X.CurrentTime)
                session.sync()
                time.sleep(0.5)
                # From Open game to the recent game, the first after its heading.
                press(session, ["Tab"] * 4 + ["Return"])
            window, _ = wait_for_picture(session, player, folder / save, expected, timeout)
            close_window(session, window)
            if player.wait(timeout=30) != 0:
                raise Failure(f"The player closed with {player.returncode}")
            if (folder / save).read_bytes() != expected:
                raise Failure("Progress changed on close")
            if ordinary.exists():
                raise Failure("The player also used the ordinary profile")
        except (Failure, subprocess.TimeoutExpired) as error:
            place = "used" if ordinary.exists() else "did not use"
            output = log_path.read_text(errors="replace")[-2000:]
            raise Failure(f"Portable {step}: {error}. It {place} the ordinary profile. "
                          f"Output:\n{output}") from None
        finally:
            if player.poll() is None:
                player.kill()
                player.wait()
        if step == "play":
            folder.rename(moved)
            folder = moved
            earned = b"\xa5" * (len(expected) - 4)
            (folder / save).write_bytes(bytes(4) + earned)
            expected = expected[:4] + earned


def failures(binary, directory):
    """Start the player so that it can't run, and see whether it asks the desktop to say why.

    A socket stands in for the session bus. It only counts connections. A
    terminal shows the reason itself, and help is no failure.
    """
    env = player_env()
    blind = {key: value for key, value in env.items() if key != "DISPLAY"}
    cases = (("a wrong option", ["--nope"], env, False, 2, 1),
             ("a wrong option in a terminal", ["--nope"], env, True, 2, 0),
             ("no display", [], blind, False, 1, 1),
             ("help", ["--help"], env, False, 0, 0))
    address = directory / "bus"
    log_path = directory / "failures.log"
    with socket.socket(socket.AF_UNIX) as bus, log_path.open("xb") as log:
        bus.bind(str(address))
        bus.listen()
        bus.settimeout(0.05)
        for case, options, variables, terminal, status, asked in cases:
            controller, end = os.openpty()
            try:
                player = subprocess.Popen(
                    [binary, "--profile", directory / "failures", *options], cwd=directory,
                    env={**variables, "DBUS_SESSION_BUS_ADDRESS": f"unix:path={address}"},
                    stdout=log, stderr=end if terminal else log, stdin=subprocess.DEVNULL,
                )
                try:
                    count, limit = 0, time.monotonic() + 30
                    waiting = True
                    while waiting:
                        # After the end, count what is still in the queue.
                        waiting = player.poll() is None
                        if time.monotonic() > limit:
                            raise Failure(f"The player did not exit ({case})")
                        try:
                            bus.accept()[0].close()
                            count += 1
                            waiting = True
                        except TimeoutError:
                            pass
                finally:
                    if player.poll() is None:
                        player.kill()
                        player.wait()
            finally:
                os.close(controller)
                os.close(end)
            if (player.returncode, count) != (status, asked):
                output = log_path.read_text(errors="replace")[-2000:]
                raise Failure(f"Expected status {status} and {asked} messages with {case}, "
                              f"not {player.returncode} and {count}. Output: {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, nargs="?")
    parser.add_argument("--executable", type=Path, help="boot a local development binary instead")
    parser.add_argument("--boot", action="store_true", help="boot a public guest under Linux Xvfb")
    args = parser.parse_args()
    if bool(args.package) == bool(args.executable) or (args.executable and args.boot):
        parser.error("specify PACKAGE [--boot] or --executable FILE")
    try:
        with tempfile.TemporaryDirectory() as temp:
            work = Path(temp)
            if args.executable:
                binary = args.executable.resolve(strict=True)
            else:
                binary = check_package(args.package, work / "unpacked")
                print(f"Verified {args.package.name} including the file inventory and runtime")
            if args.boot or args.executable:
                if not sys.platform.startswith("linux") or (args.boot and binary.name == "pinch64.exe"):
                    raise Failure("Boot checks require Linux and a Linux player")
                from Xlib import display

                # Closing the last client resets Xvfb. A new connection for
                # the launcher check can be lost during that reset.
                with closing(display.Display()) as session:
                    red = boot(binary, work, session)
                    print(f"Matched 32 KiB SRAM, observed {red:.0%} red and closed normally")
                    launch(binary, work, session)
                    print("A launched game exited with 0 after End game and after a close, "
                          "and a missing one with 3")
                    portable(binary, work, session)
                    print("A portable copy resumed its game from Home after its folder moved")
                failures(binary, work)
                print("The desktop was asked to say why the player can't start")
    except (Failure, ImportError, OSError, ValueError, subprocess.SubprocessError,
            tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"check_player: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
