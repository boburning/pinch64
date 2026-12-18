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
        for module in ("checkpoint", "common", "dispatch", "git_hooks", "protection",
                       "review", "verification", "workspace"):
            path = SOURCE / (module + ".py")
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
    if "files" in config:
        saved = {Path(k): v.encode() for k, v in config["files"].items()}
        allowed = {repo.common / "hooks/pre-commit", repo.common / "hooks/pre-push",
                   repo.main / ".codex/hooks.json"}
        if not saved.keys() <= allowed:
            raise ValueError("Unexpected installation path")
        return saved
    if digest(artifact.read_bytes()) != config["version"]:
        raise ValueError("Installed archive changed")
    command = shlex.join([config["python"], "-I", "-B", "-S", str(artifact), repo.key])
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
            wrapper = f"{command} {action} || echo 'Pinch64 hook unavailable' >&2"
            output[repo.common / "hooks" / action] = f"#!/bin/sh\n{wrapper}\n".encode()
    return output


def check(repo, config):
    current = files(repo, config)
    for path, data in current.items():
        if path.parent.is_symlink() or path.is_symlink() or not path.is_file() or path.read_bytes() != data:
            raise ValueError("Installed hook missing or changed. Preserve local edits and reconcile manually.")
    return current


def activate(repo, old, new):
    before = check(repo, old)
    if new:
        artifact = repo.home / (new["version"] + ".pyz")
        if digest(artifact.read_bytes()) != new["version"]:
            raise ValueError("Invalid hook archive")
    after = files(repo, new)
    if new.get("git") and subprocess.run(
            ["git", "config", "--get", "core.hooksPath"], capture_output=True).returncode != 1:
        raise ValueError("Existing core.hooksPath. Resolve the conflict manually.")
    if old == new:
        return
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
    if args.action != "install" and (args.codex or args.git):
        parser.error("Use install to select integrations")
    if args.action != "checkpoint" and (args.show or args.clear):
        parser.error("Select checkpoint to show or clear a handoff")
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
            if old.get("git"):
                for name in ("pre-commit", "pre-push"):
                    effective = git("rev-parse", "--path-format=absolute", "--git-path",
                                    "hooks/" + name, cwd=repo.root).rstrip(b"\n")
                    if Path(os.fsdecode(effective)) != repo.common / "hooks" / name:
                        raise ValueError("Git resolves a different hook directory. Check core.hooksPath.")
            if old and digest((repo.home / (old["version"] + ".pyz")).read_bytes()) != old["version"]:
                raise ValueError("Installed hook archive changed")
            print(json.dumps({k: v for k, v in old.items() if k != "files"} or {"installed": False}))
            if old and digest(bundle()) != old["version"]:
                print("Source differs from installed copy. Review before update.")
            if args.action == "doctor":
                if old and not os.access(old["python"], os.X_OK):
                    raise ValueError("Installed interpreter unavailable")
                if old.get("git") and any(not os.access(path, os.X_OK)
                                          for path in files(repo, old) if not path.suffix):
                    raise ValueError("Git hook is no longer executable")
                print(git("--version").decode().strip())
                for tool in ("codex", "rustfmt"):
                    print(tool, shutil.which(tool) or "missing")
        else:
            if args.action == "install" and args.codex:
                if git("ls-files", "--", ".codex/hooks.json", cwd=repo.main):
                    raise ValueError("Refusing to replace a versioned configuration")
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
                snapshots = {str(k): v.decode() for k, v in files(repo, new).items()}
                new["files"] = snapshots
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
