# SPDX-License-Identifier: GPL-3.0-or-later
"""Install reviewed code per clone. Nothing is enabled on checkout."""
import argparse
import io
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import zipfile

SOURCE = Path(__file__).resolve().parent
sys.path.insert(0, str(SOURCE))
from checkpoint import manual
from common import Repo, atomic, digest, git, locked, read, save


def bundle():
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as archive:
        for path in sorted(SOURCE.glob("*.py")):
            if path.name == "manage.py" or path.name.startswith("test_"):
                continue
            name = "__main__.py" if path.name == "dispatch.py" else path.name
            archive.writestr(zipfile.ZipInfo(name), path.read_bytes())
        archive.writestr(zipfile.ZipInfo("events.json"),
                         (SOURCE / "codex-hooks.template.json").read_bytes())
        archive.writestr(zipfile.ZipInfo("select_checks.py"),
                         (SOURCE.parent / "ci/select_checks.py").read_bytes())
    return buf.getvalue()


def files(repo, config):
    if not config:
        return {}
    artifact = repo.home / (config["version"] + ".pyz")
    if digest(artifact.read_bytes()) != config["version"]:
        raise ValueError("Installed archive changed")
    command = shlex.join([config["python"], "-I", "-B", str(artifact), repo.key])
    output = {}
    if config["codex"]:
        with zipfile.ZipFile(artifact) as archive:
            events = json.loads(archive.read("events.json"))
        hooks = {}
        for name, matcher in events.items():
            handler = {"type": "command", "command": command + " codex",
                       "timeout": 1 if name in ("SessionEnd", "Interrupt") else 5}
            group = {"hooks": [handler]}
            if matcher:
                group["matcher"] = matcher
            hooks[name] = [group]
        path = repo.main / ".codex/hooks.json"
        output[path] = (json.dumps({"hooks": hooks}, indent=2) + "\n").encode()
    if config["git"]:
        for action in ("pre-commit", "pre-push"):
            output[repo.common / "hooks" / action] = (
                f"#!/bin/sh\nexec {command} {action}\n").encode()
    return output


def check(repo, config):
    current = files(repo, config)
    for path, data in current.items():
        if path.parent.is_symlink() or path.is_symlink() or not path.is_file() or path.read_bytes() != data:
            raise ValueError("Installed hook missing or changed. Preserve local edits and reconcile manually.")
    return current


def activate(repo, old, new):
    before = check(repo, old)
    after = files(repo, new)
    if new.get("git") and subprocess.run(
            ["git", "config", "--get", "core.hooksPath"], capture_output=True).returncode != 1:
        raise ValueError("Existing core.hooksPath. Resolve the conflict manually.")
    for path in after:
        if path.parent.is_symlink() or path.is_symlink() or (path not in before and path.exists()):
            raise ValueError("Existing hook configuration. No files overwritten.")
        path.parent.mkdir(exist_ok=True)
    changed = []
    try:
        for path in sorted(before.keys() | after.keys()):
            if path in after:
                atomic(path, after[path], 0o600 if path.suffix else 0o700, path not in before)
            else:
                path.unlink()
            changed.append(path)
        save(repo.home / "installation.json", {"current": new, "previous": old if new else {}})
    except BaseException:
        for path in reversed(changed):
            if path in before:
                atomic(path, before[path], 0o600 if path.suffix else 0o700)
            else:
                path.unlink(missing_ok=True)
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["install", "update", "rollback", "status",
                                         "doctor", "uninstall", "purge", "checkpoint"])
    parser.add_argument("--codex", action="store_true")
    parser.add_argument("--git", action="store_true")
    parser.add_argument("--session", default=os.environ.get("CODEX_THREAD_ID"))
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--show", action="store_true")
    group.add_argument("--clear", action="store_true")
    args = parser.parse_args()
    if sys.platform not in ("linux", "darwin"):
        parser.error("Native qualification required before activating on this platform")
    repo = Repo()
    with locked(repo.home):
        info = read(repo.home / "installation.json")
        old = info.get("current", {})
        if args.action == "checkpoint":
            return manual(repo, args)
        if args.action == "purge":
            sessions = repo.home / "sessions"
            if sessions.is_dir():
                shutil.rmtree(sessions)
            return
        if args.action in ("status", "doctor"):
            check(repo, old)
            print(json.dumps(old or {"installed": False}))
            if old and digest(bundle()) != old["version"]:
                print("Source differs from installed copy. Review before update.")
            if args.action == "doctor":
                print(git("--version").decode().strip())
                for tool in ("codex", "rustfmt"):
                    print(tool, shutil.which(tool) or "missing")
        else:
            if args.action == "install" and not (args.git or args.codex):
                parser.error("Select --codex and/or --git")
            if args.action != "install" and not old:
                parser.error("No local installation")
            new = {}
            if args.action == "rollback":
                new = info.get("previous")
                if not new:
                    parser.error("No previous version")
            elif args.action != "uninstall":
                data = bundle()
                version = digest(data)
                path = repo.home / (version + ".pyz")
                if not path.exists():
                    atomic(path, data, new=True)
                new = dict(version=version, python=sys.executable,
                           codex=args.codex or old.get("codex", False),
                           git=args.git or old.get("git", False))
            activate(repo, old, new)
            old = new
            print("Local hooks", args.action, "complete")
        if old.get("codex"):
            print("Check /hooks for pending trust after installation or changes.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
