#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Opt-in preparation of one private test input outside the checkout."""

import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import threading
import urllib.error
import urllib.parse
import urllib.request
import zipfile

LIMIT = 128 * 1024 * 1024
INDEX = "pinch64-testing/catalog.json"
SUFFIXES = {".bin", ".rom", ".z64", ".v64", ".n64", ".gb", ".gbc", ".ndd",
            ".mpk", ".srm", ".sav", ".eep", ".fla", ".sra", ".txt"}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise ValueError("library redirect refused")


def download(name):
    host = os.environ.get("PINCH64_LIBRARY_HOST", "")
    if not re.fullmatch(r"[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+", host):
        raise ValueError("set PINCH64_LIBRARY_HOST to your approved HTTPS hostname")
    request = urllib.request.Request("https://" + host + "/" + urllib.parse.quote(name))
    request.add_header("User-Agent", "pinch64-private-library/1")
    client = os.environ.get("PINCH64_CF_CLIENT_ID")
    secret = os.environ.get("PINCH64_CF_CLIENT_SECRET")
    if bool(client) != bool(secret):
        raise ValueError("incomplete library credential pair")
    if client:
        if any(not value.isascii() or not value.isprintable() or value.strip() != value
               for value in (client, secret)):
            raise ValueError("invalid library credential format")
        request.add_unredirected_header("CF-Access-Client-Id", client)
        request.add_unredirected_header("CF-Access-Client-Secret", secret)
    try:
        response = urllib.request.build_opener(NoRedirect()).open(request, timeout=60)
    except urllib.error.HTTPError as error:
        raise ValueError(f"library request failed (HTTP {error.code})") from None
    except (OSError, ValueError, http.client.HTTPException):
        raise ValueError("library connection failed") from None
    with response:
        if response.status != 200:
            raise ValueError("expected a complete HTTP 200 response")
        return read_limited(response, 4 * 1024 * 1024 if name == INDEX else LIMIT)


def read_limited(stream, limit):
    data = stream.read(limit + 1)
    if not data or len(data) > limit:
        raise ValueError("empty or oversized input")
    return data


def publish(path, data):
    with tempfile.TemporaryDirectory(dir=path.parent) as work:
        temp = Path(work) / "input"
        temp.write_bytes(data)
        temp.chmod(0o600)
        temp.replace(path)


def catalog(cache, offline):
    path = cache / "catalog.json"
    data = path.read_bytes() if offline else download(INDEX)
    entries = json.loads(data)
    if not isinstance(entries, dict):
        raise ValueError("expected a library catalog")
    for name, digest in entries.items():
        if (not name.startswith(("roms/", "bios/", "pinch64-testing/"))
                or any(not part or part.startswith(".") for part in name.split("/"))
                or "\\" in name or not name.isprintable()
                or not isinstance(digest, str) or not re.fullmatch("[a-f0-9]{64}", digest)):
            raise ValueError("invalid library catalog entry")
    if not offline:
        publish(path, data)
    return entries


def run_7z(command, limit):
    # Read stdout only. The archive never supplies filesystem destinations.
    with subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL,
                          env={"PATH": os.defpath, "LANG": "C.UTF-8"}) as proc:
        watchdog = threading.Timer(60, proc.kill)
        watchdog.start()
        try:
            data = read_limited(proc.stdout, limit)
            if proc.wait():
                raise ValueError("7z command failed")
            return data
        finally:
            watchdog.cancel()
            if proc.poll() is None:
                proc.kill()


def unpack_7z(path):
    tool = shutil.which("7zz") or shutil.which("7z")
    if not tool:
        raise ValueError("install 7-Zip for .7z inputs")
    listing = run_7z([tool, "l", "-t7z", "-slt", "-ba", str(path)], 65536)
    # Technical listings include explicit parent directories on some archives.
    files = [entry for entry in listing.split(b"\n\n") if entry.strip()
             and not re.search(rb"^Attributes = D", entry, re.M)]
    if len(files) != 1 or not files[0].startswith(b"Path = "):
        raise ValueError("expected one 7z file")
    name = files[0].splitlines()[0].removeprefix(b"Path = ").decode()
    data = run_7z([tool, "x", "-t7z", "-so", "-p-", str(path)], LIMIT)
    return name, data


def prepare(cache, name, digest, offline):
    suffix = Path(name).suffix.lower()
    source = cache / (digest + ".source")
    if source.is_file():
        with source.open("rb") as stream:
            data = read_limited(stream, LIMIT)
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError("corrupt cached source, remove " + str(source))
    else:
        if offline:
            raise ValueError("source unavailable offline")
        data = download(name)
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError("download SHA-256 mismatch")
        publish(source, data)

    if suffix == ".zip":
        with zipfile.ZipFile(source) as archive:
            files = [item for item in archive.infolist() if not item.is_dir()]
            if len(files) != 1 or files[0].file_size > LIMIT:
                raise ValueError("expected one bounded ZIP member")
            with archive.open(files[0]) as member:
                data = read_limited(member, LIMIT)
            suffix = Path(files[0].filename).suffix.lower()
    elif suffix == ".7z":
        member, data = unpack_7z(source)
        suffix = Path(member).suffix.lower()
    if suffix not in SUFFIXES:
        raise ValueError("unsupported test input type")
    # Never use remote names as local paths or expose the source cache for writing.
    output = cache / (digest + suffix)
    publish(output, data)
    return output


def private_cache():
    cache = Path.home() / ".cache" / "pinch64" / "private-library"
    checkout = Path(__file__).resolve().parents[2]
    if cache.is_symlink() or cache.resolve().is_relative_to(checkout):
        raise ValueError("private cache must be outside the checkout")
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    if cache.stat().st_mode & 0o077:
        raise ValueError("use an owner-only private cache directory")
    return cache


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true", help="only use cached inputs")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list").add_argument("query", help="case-insensitive substring")
    commands.add_parser("get").add_argument("name", help="exact relative catalog path")
    args = parser.parse_args()
    try:
        cache = private_cache()
        entries = catalog(cache, args.offline)
        if args.command == "list":
            for name in sorted(entries):
                if args.query.casefold() in name.casefold():
                    print(name)
        elif args.name in entries:
            print(prepare(cache, args.name, entries[args.name], args.offline))
        else:
            parser.error("input absent from catalog")
    except ValueError as error:
        parser.error(str(error))
    except (OSError, RuntimeError, subprocess.SubprocessError, http.client.HTTPException,
            zipfile.BadZipFile):
        parser.error("could not read, unpack or cache the private input")


if __name__ == "__main__":
    main()
