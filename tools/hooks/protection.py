# SPDX-License-Identifier: GPL-3.0-or-later
"""Conservative local advice. Never execute, echo or log proposed commands."""
from pathlib import Path
import re
import shlex

from common import git

FIXTURES = {
    "crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64":
        "f522db2e31a701f82597f399e76d55c9487760d015aff9d90176b463ae39a068",
    "crates/pinch64-core/tests/fixtures/libdragon-ipl3-prod.z64":
        "7e4a1506edc288823d3cdbf5850a12e3a952b1d8ce0708cdda32e5a53c898c07",
    "crates/pinch64-headless/tests/fixtures/libdragon-rdp-coverage/rdpcoverage.z64":
        "d26f51aa3695c75191a74afb63bc2f0074ec42f5d069581eab502cfa125e3c4c",
    "crates/pinch64-headless/tests/fixtures/libdragon-rdp-scene/rdpscene.z64":
        "9cb25d09176af5b34256cc6ffc3c535cebea62193452bf8abc8350d5146732ba",
}
MEDIA = {".n64", ".z64", ".v64", ".ndd", ".d64", ".rom", ".bios", ".pif",
         ".mpk", ".sra", ".eep", ".fla", ".sav", ".srm", ".state", ".savestate"}
PRIVATE = "Check private inputs and fixture provenance before writing or publishing."
OUTSIDE = "Destination outside this checkout. Verify ownership and isolation."
AMBIGUOUS = "Check destructive shell operations manually before proceeding."


def sensitive(path):
    path = Path(path.lower())
    return (path.suffix in MEDIA | {".key", ".p12", ".pem"} or
            path.name in {".env", "id_rsa", "id_ed25519", "credentials.json", "pifdata.bin"} or
            path.name.startswith(".env.") or
            bool({"private-library", "private-exports", "private-diagnostics"} & set(path.parts)))


def destination(repo, cwd, target):
    path = (cwd / target).resolve()
    if sensitive(target) or sensitive(str(path)):
        return PRIVATE
    if not path.is_relative_to(repo.root):
        return OUTSIDE


def inspect(repo, payload):
    tool = payload["tool_name"]
    data = payload["tool_input"]
    command = data["command"]
    cwd = Path(data.get("cwd") or payload.get("cwd") or repo.root)
    if tool == "apply_patch":
        for target in re.findall(r"^\*\*\* (?:Add File|Update File|Delete File|Move to): (.+)$",
                                 command, re.MULTILINE):
            warning = destination(repo, cwd, target)
            if warning:
                return warning
        return None
    try:
        words = shlex.split(command)
    except ValueError:
        return AMBIGUOUS
    if not words:
        return None
    if re.search(r"[;&|\n`]|\$\(", command):
        if re.search(r"\b(rm|reset|clean|remove|add|mv|cp)\b", command):
            return AMBIGUOUS
        return None
    if words[0] == "git":
        words.pop(0)
        while words[:1] == ["-C"] and len(words) > 1:
            cwd = (cwd / words[1]).resolve()
            words = words[2:]
        if words[:2] == ["worktree", "remove"] and set(words) & {"-f", "--force"}:
            return "Verify ownership and uncommitted changes before forced worktree removal."
        if words[:1] == ["reset"] and "--hard" in words:
            return "Verify checkout ownership and recoverable edits before hard reset."
        if words[:1] == ["clean"] and any(
                re.fullmatch(r"-[dfxXq]*f[dfxXq]*|--force", arg) for arg in words):
            if not cwd.resolve().is_relative_to(repo.root) or git(
                    "status", "--porcelain", "--ignored", cwd=cwd, timeout=2):
                return "Forced cleanup may remove uncommitted or ignored files."
        if words[:1] not in (["add"], ["rm"], ["mv"]):
            return None
    elif words[0] in ("cp", "mv"):
        words = words[:1] + words[-1:]
    elif words[0] not in ("rm", "touch", "tee"):
        words = ["redirect"] + re.findall(r">+\s*([^\s]+)", command)
    for target in words[1:]:
        if not target.startswith("-"):
            warning = destination(repo, cwd, target)
            if warning:
                return warning
    return None
