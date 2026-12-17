# SPDX-License-Identifier: GPL-3.0-or-later
"""Local Git discovery and private atomic state."""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def git(*args, cwd=None, timeout=5, data=None):
    return subprocess.run(
        ["git", "--no-optional-locks", "-c", "core.fsmonitor=false", *args],
        input=data, cwd=cwd, capture_output=True, check=True, timeout=timeout,
        env=dict(os.environ, GIT_NO_LAZY_FETCH="1", GIT_TERMINAL_PROMPT="0"),
    ).stdout


def digest(data):
    return hashlib.sha256(data).hexdigest()


def private(path):
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    if path.is_symlink() or path.stat().st_uid != os.getuid() or path.stat().st_mode & 0o077:
        raise ValueError("Expected an owner-only directory")
    return path


def atomic(path, data, mode=0o600, new=False):
    fd, name = tempfile.mkstemp(dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
            os.fchmod(fd, mode)
        if new:
            os.link(name, path)
        else:
            os.replace(name, path)
    finally:
        Path(name).unlink(missing_ok=True)


@contextlib.contextmanager
def locked(folder):
    import fcntl
    with (private(folder) / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def read(path):
    return json.loads(path.read_bytes()) if path.exists() else {}


def save(path, obj):
    atomic(path, json.dumps(obj, sort_keys=True).encode())


class Repo:
    def __init__(self, cwd=None):
        paths = git("rev-parse", "--path-format=absolute", "--show-toplevel",
                    "--git-common-dir", cwd=cwd).decode().splitlines()
        self.root, self.common = map(Path, paths)
        self.main = self.common.parent
        if self.common.name != ".git":
            raise ValueError("Expected a conventional non-bare clone")
        default = "Library/Application Support" if sys.platform == "darwin" else ".local/state"
        base = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / default)
        if not base.is_absolute():
            raise ValueError("Expected an absolute state path")
        self.key = digest(os.fsencode(self.common))
        self.home = (base / "pinch64-hooks" / self.key).resolve()
        # Sandbox mounts may expose an empty .git directory on a temporary root.
        if (self.home.is_relative_to(self.root) or self.home.is_relative_to(self.main)
                or any((parent / ".git").is_file() or (parent / ".git/HEAD").is_file()
                       for parent in (self.home, *self.home.parents))):
            raise ValueError("Private hook state must be outside the checkout")
        self.sessions = self.home / "sessions" / digest(os.fsencode(self.root))
