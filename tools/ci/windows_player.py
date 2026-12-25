# SPDX-License-Identifier: GPL-3.0-or-later
"""Select native Windows checks on the entire PR merge, using its base policy."""

import re
import subprocess
import sys

# The paired run tests the development command on the same SHA as qualification.
PILOT = {
    ".github/workflows/windows-player.yml",
    ".github/workflows/windows-session.yml",
    "tools/ci/windows_player.py",
    "tools/ci/windows_development.cmd",
    "tools/ci/windows_installed.ps1",
    "tools/ci/windows_shortcut.ps1",
    "tools/package/player.py",
}
FULL = ("qualification", "session")
PAIRED = ("qualification", "pilot")


def routes(path):
    """Return player and session coverage. Unknown/shared inputs get both."""
    # AppImage assets are Linux-only, but check_player imports appimage.py
    # when verifying Windows archives too.
    if (path in ("tools/package/test_appimage.py",
                 "tools/package/preview.py", "tools/package/test_preview.py",
                 "tools/package/README.md")
            or path.startswith("tools/package/appimage/")):
        return "none", "none"
    if (path.startswith("tools/package/")
            or path in ("tools/bench/roms.py", ".github/workflows/release.yml")):
        return "qualification", "none"
    if path == "tools/ci/test_windows_player.py":
        return FULL
    # Headless cartridge_run tests launch both map tools. map_build.py
    # loads map_share.py, which also executes route_compare.py.
    if path in ("tools/bench/map_build.py", "tools/bench/map_share.py", "tools/bench/route_compare.py"):
        return "none", "session"
    if (path.startswith(("docs/", "site/", "android/", "conformance/", ".agents/", ".claude/",
                         ".github/", "tools/site/", "tools/bench/", "tools/quic-trial/",
                         "tools/ci/", "tools/catalog/", "tools/skills/", "tools/hooks/"))
            or path in ("README.md", "CONTRIBUTING.md", "AGENTS.md", "CLAUDE.md",
                        "SECURITY.md", "renovate.json", "deny.toml")
            or re.fullmatch(r"crates/pinch64-[-a-z0-9]+/README\.md", path)):
        return "none", "none"

    # Player notices, trainer IPL3, native icon and packaged artwork.
    if (path.startswith("crates/pinch64-slint/ui/brand/")
            or path in ("crates/pinch64-core/src/ipl2_checksum.rs",
                        "crates/pinch64-core/src/rsp_divider.rs",
                        "crates/pinch64-core/src/save_boards.rs",
                        "crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64")):
        return FULL
    # The release and standalone service tests read the patch fixtures
    # and both images. Slint controls also use the unpatched overlay.
    if (path.startswith("crates/pinch64-desktop/tests/support/")
            or path in ("crates/pinch64-headless/tests/fixtures/libdragon-crash/crash.z64",
                        "crates/pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64",
                        "crates/pinch64-headless/tests/fixtures/libdragon-overlay/patched.bps",
                        "crates/pinch64-headless/tests/fixtures/libdragon-overlay/flips.bps")):
        return "development", "session"
    # The diagnostic desktop uses SDL sound, gamepad, input and diagnostics.
    # Other settings and UI adapters belong to the standalone player.
    if re.fullmatch(r"crates/pinch64-sdl/src/(gamepad|input|lib|sound)(/.+)?\.rs", path):
        return "development", "session"
    if (path.startswith("crates/pinch64-slint/ui/")
            or re.fullmatch(r"crates/pinch64-(slint|player|room|rdp|sdl)/src/.+\.rs", path)):
        return "development", "none"
    # The trainer uses native-rsp and rdp, not native-cpu or room. The
    # session builds the cartridge runner with native-cpu. It also tests
    # standalone saves and Slint, so core/host edits need no second build.
    if path == "crates/pinch64-headless/src/run/room.rs":
        return "none", "none"
    if (path == "crates/pinch64-headless/src/run/cpu_interval.rs"
            or re.fullmatch(r"crates/pinch64-(core|native|host|desktop|libretro|android)/src/.+\.rs", path)
            or re.fullmatch(r"crates/pinch64-(desktop|libretro|headless)/tests/.+", path)
            or path.startswith("cases/")):
        return "none", "session"
    if re.fullmatch(r"crates/pinch64-[-a-z0-9]+/tests/.+", path):
        return "none", "none"
    # Includes headless trainer sources, manifests, lockfiles, generated and
    # compiler inputs, build scripts, native sources and unseen dependencies.
    return FULL


def select(diff):
    records = diff.split(b"\0")
    if len(records) < 3 or len(records) % 2 != 1 or records[-1]:
        return PAIRED
    player, session = "none", "none"
    for header, path in zip(records[::2], records[1::2]):
        try:
            path = path.decode()
        except UnicodeDecodeError:
            path = ""
        if path in PILOT:
            return PAIRED
        # --no-renames exposes both the old and new path. A deletion, mode
        # change or submodule is never eligible for narrower verification.
        if not re.fullmatch(
            rb":(?:100644 100644 [0-9a-f]+ [0-9a-f]+ M|000000 100644 0+ [0-9a-f]+ A)",
            header,
        ):
            player, session = FULL
            continue
        selected, extra = routes(path)
        if selected == "qualification" or player == "none":
            player = selected
        if extra == "session":
            session = extra
    return player, session


def selection():
    try:
        diff = subprocess.run(
            ["git", "diff", "--raw", "-z", "--no-renames", "--no-ext-diff",
             "--ignore-submodules=none", "HEAD^1", "HEAD", "--"],
            check=True, capture_output=True,
        ).stdout
    except (OSError, subprocess.SubprocessError):
        print("Diff unavailable. Running the Windows session and both player profiles.", file=sys.stderr)
        return PAIRED
    return select(diff)


if __name__ == "__main__":
    job, = sys.argv[1:]
    print(selection()[("player", "session").index(job)], end="")  # No CR in Bash.
