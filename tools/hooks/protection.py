# SPDX-License-Identifier: GPL-3.0-or-later
"""Conservative local advice. Never execute, echo or log proposed commands."""
import os
from pathlib import Path
import re
import shlex
import stat

from common import digest, git

FIXTURES = {
    "crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64":
        "f522db2e31a701f82597f399e76d55c9487760d015aff9d90176b463ae39a068",
    "crates/pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64":
        "7e4a1506edc288823d3cdbf5850a12e3a952b1d8ce0708cdda32e5a53c898c07",
    "crates/pinch64-headless/tests/fixtures/libdragon-crash/crash.z64":
        "86d25f352a166c2b3a1c2a194668be38888bd7cf48becdaa03399776fef0c8a8",
    "crates/pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64":
        "bdb794689cbcd3bd1b7767745ddd1195167eab708e82260595f18dde954d87a7",
    "crates/pinch64-headless/tests/fixtures/libdragon-rdp-coverage/rdpcoverage.z64":
        "d26f51aa3695c75191a74afb63bc2f0074ec42f5d069581eab502cfa125e3c4c",
    "crates/pinch64-headless/tests/fixtures/libdragon-rdp-scene/rdpscene.z64":
        "9cb25d09176af5b34256cc6ffc3c535cebea62193452bf8abc8350d5146732ba",
    "crates/pinch64-headless/tests/fixtures/libdragon-sc64-usb/usblog.z64":
        "68c4662fcb9c833daa67acffcd548e1d827bf32c89582591e5a299bafcb08251",
    "crates/pinch64-headless/tests/fixtures/libdragon-training/training.z64":
        "4feb7b4daf540c0c97aa00c8c156c9ed4a9e79d375d60515340cf4cc74166bb7",
}
MEDIA = {".n64", ".z64", ".v64", ".ndd", ".d64", ".rom", ".bios", ".pif",
         ".mpk", ".sra", ".eep", ".fla", ".sav", ".srm", ".state", ".savestate"}
PRIVATE = "Check private inputs and fixture provenance before writing or publishing."
OUTSIDE = "Destination outside this checkout. Verify ownership and isolation."
AMBIGUOUS = "Uncertain shell or Git scope. Check private inputs and destructive operations manually."


def sensitive(path):
    path = Path(path.lower())
    return (path.parts[-2:] == (".codex", "hooks.json") or
            path.suffix in MEDIA | {".key", ".p12", ".pem"} or
            path.name in {".env", "id_rsa", "id_ed25519", "credentials.json", "pifdata.bin"} or
            path.name.startswith(".env.") or
            bool({"private-library", "private-exports", "private-diagnostics"} & set(path.parts)))


def destination(repo, cwd, target):
    path = (cwd / target).resolve()
    if sensitive(target) or sensitive(str(path)):
        return PRIVATE
    if not path.is_relative_to(repo.root):
        return OUTSIDE


def approved_fixture(root, path):
    # Only examine exact public fixture paths. Never follow a replacement symlink.
    name = path.relative_to(root).as_posix()
    if name not in FIXTURES:
        return False
    try:
        if path.resolve() != path or not stat.S_ISREG(path.lstat().st_mode):
            return False
        with open(path, "rb", opener=lambda p, flags: os.open(
                p, flags | os.O_NOFOLLOW | os.O_NONBLOCK)) as stream:
            mode = os.fstat(stream.fileno()).st_mode
            if not stat.S_ISREG(mode) or mode & 0o111:
                return False
            return digest(stream.read(1024 * 1024)) == FIXTURES[name]
    except (OSError, RuntimeError):
        return False


def staging(repo, cwd, args):
    """Ask Git for candidate names only. Never invoke the proposed add command."""
    if not cwd.is_relative_to(repo.root):
        return OUTSIDE
    paths = []
    external = dry_run = False
    all_paths = update = force = literal = False
    options = iter(args)
    for arg in options:
        if not literal and arg == "--":
            literal = True
        elif not literal and arg.startswith("-"):
            if arg.startswith("--"):
                if arg in ("--dry-run", "--no-dry-run"):
                    dry_run = arg == "--dry-run"
                elif arg == "--all":
                    all_paths = True
                elif arg == "--update":
                    update = True
                elif arg == "--force":
                    force = True
                elif arg.split("=", 1)[0] == "--pathspec-from-file":
                    if "=" not in arg:
                        next(options, None)
                    external = True
                else:
                    return AMBIGUOUS
            elif re.fullmatch("-[nAufqv]+", arg):
                dry_run |= "n" in arg
                all_paths |= "A" in arg
                update |= "u" in arg
                force |= "f" in arg
            else:
                return AMBIGUOUS
        else:
            paths.append(arg)
    if dry_run:
        return None
    if external:
        return "Check staging paths from the external pathspec for private inputs."
    if not paths and not (all_paths or update):
        return None
    for target in paths:
        path = Path(os.path.abspath(cwd / target))
        if not path.is_relative_to(repo.root):
            return OUTSIDE
        ordinary = not target.startswith(":") and not any(c in target for c in "*?[")
        if ordinary:
            warning = destination(repo, cwd, target)
            if warning and not approved_fixture(repo.root, path):
                return warning
    # -A/-u without a pathspec applies to the whole checkout, even below its root.
    flags = ["--modified"]
    if not update:
        flags.append("--others")
        if not force:
            flags.append("--exclude-standard")
    candidates = git("ls-files", "-z", "--full-name", *flags, "--", *paths,
                     cwd=cwd if paths else repo.root, timeout=2)
    for raw in candidates.split(b"\0"):
        name = os.fsdecode(raw)
        if not name or not sensitive(name):
            continue
        path = repo.root / name
        if (path.is_symlink() or path.exists()) and not approved_fixture(repo.root, path):
            return PRIVATE
    return None


def simple(repo, cwd, words):
    if not words:
        return None
    if words[0] == "git":
        words = words[1:]
        configured = False
        while len(words) > 1 and words[0] in ("-C", "-c"):
            if words[0] == "-C":
                cwd = (cwd / words[1]).resolve()
            else:
                configured = True  # Never execute proposed Git configuration.
            words = words[2:]
        if words and words[0].startswith("-") and set(words) & {"add", "rm", "mv", "reset", "clean"}:
            return AMBIGUOUS
        if words[:1] == ["add"]:
            return AMBIGUOUS if configured else staging(repo, cwd, words[1:])
        if words[:2] == ["worktree", "remove"] and set(words) & {"-f", "--force"}:
            return "Verify ownership and uncommitted changes before forced worktree removal."
        if words[:1] == ["reset"] and "--hard" in words:
            return "Verify checkout ownership and recoverable edits before hard reset."
        if words[:1] == ["clean"] and any(
                re.fullmatch(r"-[dfxXq]*f[dfxXq]*|--force", arg) for arg in words):
            if not cwd.is_relative_to(repo.root) or git(
                    "status", "--porcelain", "--ignored", cwd=cwd, timeout=2):
                return "Forced cleanup may remove uncommitted or ignored files."
        if words[:1] not in (["rm"], ["mv"]):
            return None
    elif words[0] not in ("cp", "mv", "rm", "touch", "tee"):
        if ("git" in words and "add" in words and words[0] not in ("echo", "printf")):
            return AMBIGUOUS
        return None
    positional = False
    for index, target in enumerate(words[1:], 1):
        if target == "--" and not positional:
            positional = True
        elif positional or not target.startswith("-"):
            warning = destination(repo, cwd, target)
            if warning == OUTSIDE and words[0] == "cp" and index < len(words) - 1:
                continue  # A read-only source can live outside the checkout.
            if warning:
                return warning
    return None


# Identify operators before removing quotes. A quoted or escaped operator
# is just a word. Discard only descriptors directly attached to redirects.
SHELL_PARTS = re.compile(
    r"""(?P<skip>[ \t]+|\#.*|[0-9]+(?=[<>]))"""
    r"""|(?P<operator>&>>|&>|>>|>\||>&|<&|&&|\|\||\|&|[;&|<>])"""
    r"""|(?P<word>(?:\\.|'[^']*'|"(?:[^"\\]|\\.)*"|[^ \t;&|<>'"\\])+)"""
)


def tokens(command):
    pos = 0
    while pos < len(command):
        match = SHELL_PARTS.match(command, pos)
        if not match:
            raise ValueError("Unsupported shell quoting")
        pos = match.end()
        if match["operator"]:
            yield True, match["operator"]
        elif match["word"]:
            word, = shlex.split(match["word"])
            yield False, word


def inspect(repo, payload):
    data = payload["tool_input"]
    command = data["command"]
    cwd = (repo.root / (data.get("cwd") or payload.get("cwd") or ".")).resolve()
    if payload["tool_name"] == "apply_patch":
        for target in re.findall(r"^\*\*\* (?:Add File|Update File|Delete File|Move to): (.+)$",
                                 command, re.MULTILINE):
            warning = destination(repo, cwd, target)
            if warning:
                return warning
        return None
    if re.search(r"[\n`$(){}]", command):
        if re.search(r"\b(rm|reset|clean|remove|add|mv|cp|tee|touch)\b|>", command):
            return AMBIGUOUS
        return None
    try:
        stream = iter(list(tokens(command)))
    except ValueError:
        return AMBIGUOUS
    # Keep shell redirects out of Git pathspecs, including the descriptor in
    # "2>&1". Treat descriptor duplication separately from file destinations.
    words = []
    redirected = None
    for operator, token in stream:
        if not operator:
            words.append(token)
        elif token in (">", ">|", ">>", "&>", "&>>", "<", ">&", "<&"):
            is_operator, target = next(stream, (True, None))
            if is_operator:
                return AMBIGUOUS
            if token in (">&", "<&") and (target.isdigit() or target == "-"):
                continue
            if token != "<" and target != os.devnull:
                warning = destination(repo, cwd, target)
                if warning == PRIVATE:
                    return warning
                redirected = redirected or warning
        else:
            if words[:1] == ["cd"] and len(words) == 2:
                cwd = (cwd / words[1]).resolve()
            warning = simple(repo, cwd, words)
            if warning:
                return warning
            words = []
    return simple(repo, cwd, words) or redirected
