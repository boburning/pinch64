#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Package a local x64 driver check from committed Pinch64 and renderer sources."""

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import libretro
import player
from package_inputs import Failure, collect, metadata, parse_tree, run
from player_notices import core_notices, package

EXAMPLE = "driver-check"
TARGET = player.TARGET
SUFFIX = ".exe" if player.WINDOWS else ""
CRATE = "pinch64-rdp"


def selection(source):
    cases = json.loads((source / "crates/pinch64-rdp/examples/driver-check/fixtures.json").read_bytes())
    names = set()
    for case in cases:
        key = case["binary"], case["test"]
        if not all(word.isidentifier() for word in key) or key in names:
            raise Failure(f"invalid or duplicate fixture {key}")
        if not case["expectation"].strip() or case["renderers"] < 1:
            raise Failure(f"missing fixture expectations for {key}")
        names.add(key)
    if not names:
        raise Failure("no driver fixtures")
    return cases


def artifacts(lines, kind, expected):
    """Take only Cargo's actual example and integration executable paths."""
    files, digests = {}, {}
    for line in lines.splitlines():
        message = json.loads(line)
        if message["reason"] == "build-script-executed":
            for key, value in message["env"]:
                if key in ("PINCH64_RDP_SOURCE", "PINCH64_RDP_SHADER_BANK"):
                    digests[key] = value
        elif message["reason"] == "compiler-artifact" and message.get("executable"):
            target = message["target"]
            name = target["name"]
            if target["kind"] != [kind] or name in files or message["profile"]["test"] != (kind == "test"):
                raise Failure(f"unexpected Cargo executable {name}")
            files[name] = Path(message["executable"])
    if set(files) != expected or len(digests) != 2:
        raise Failure(f"expected {sorted(expected)} and renderer digests, found {sorted(files)}")
    return files, digests


def check_fixtures(stage, fixtures):
    for name in sorted({case["binary"] for case in fixtures}):
        command = [str(stage / (name + SUFFIX)), "--list", "--format", "terse"]
        tests = run(command, stage).splitlines()
        ignored = run([*command, "--ignored"], stage).splitlines()
        for case in fixtures:
            line = case["test"] + ": test"
            if case["binary"] == name and (tests.count(line) != 1 or line in ignored):
                raise Failure(f"missing or ignored fixture in {name}: {line}")


def notices(source, env, commit, renderer, packages, put):
    # Include development edges for pinch64-core and the report dependencies.
    tree = run(
        ["cargo", "tree", "--frozen", "-p", CRATE, "--target", TARGET,
         "-e", "normal,dev,no-proc-macro", "--prefix", "none", "-f", "{p}|{l}"],
        source, env,
    )
    linked = parse_tree(tree, packages)
    put("LICENSE", (source / "LICENSE").read_bytes())
    copying = (source / "COPYING.md").read_bytes()
    for folder in ("docs", "site"):
        prefix = f"{libretro.REPOSITORY}/blob/{commit}/{folder}"
        copying = copying.replace(f"]({folder}/".encode(), f"]({prefix}/".encode())
    put("COPYING.md", copying)
    core_notices(source, put)
    rows = [
        "# Pinch64 driver qualification",
        "",
        "Pinch64 is GPL-3.0-or-later. See LICENSE and COPYING.md.",
        f"Source {libretro.REPOSITORY}/tree/{commit}",
        f"Renderer {libretro.EXPORT_REPOSITORY}/tree/{renderer}",
        "Renderer patches and shader generation records are in crates/pinch64-rdp.",
        "Additional permission notices are in licenses/pinch64-core/ and licenses/pinch64-host/.",
        "",
        "| Component | Version | License | Texts |",
        "| --- | --- | --- | --- |",
    ]
    missing, rustc = collect(source, env, renderer, linked, rows, put)
    if missing:
        raise Failure("missing license texts for " + ", ".join(missing))
    if player.WINDOWS:
        rows += [
            "",
            "The Microsoft Visual C++ DLLs use Visual Studio redistribution terms.",
            "See MANIFEST.json for the runtime version, direct imports and hashes.",
        ]
    put("THIRD_PARTY.md", ("\n".join(rows) + "\n").encode())
    return rustc


def build(source, work, commit, renderer, epoch):
    env = player.build_environment(work, epoch, False, os.environ)
    env["CARGO_NET_OFFLINE"] = "true"
    env["PINCH64_DRIVER_COMMIT"] = commit
    if run(["rustc", "--print", "host-tuple"], source, env).strip() != TARGET:
        raise Failure(f"expected a native {TARGET} toolchain")
    packages = metadata(source, env, "--offline", "--filter-platform", TARGET)
    registry = package(packages, "serde")[1].parent
    roots = player.map_paths(env, source, registry, [])
    cases = selection(source)
    binaries = sorted({case["binary"] for case in cases})

    flags = ["--locked", "--offline", "--release", "-p", CRATE, "--message-format=json-render-diagnostics"]
    tests = ["cargo", "test", "--no-run", *flags]
    for binary in binaries:
        tests += ["--test", binary]
    runner = ["cargo", "build", *flags, "--example", EXAMPLE]
    images, identity = artifacts(run(tests, source, env), "test", set(binaries))
    driver, check = artifacts(run(runner, source, env), "example", {EXAMPLE})
    if check != identity:
        raise Failure("different renderer inputs in driver and fixtures")
    images.update(driver)
    stage = work / "stage"
    stage.mkdir()

    def put(name, data):
        if not data:
            raise Failure(f"empty package file {name}")
        path = stage / name
        path.parent.mkdir(exist_ok=True, parents=True)
        with path.open("xb") as file:
            file.write(data)

    rustc = notices(source, env, commit, renderer, packages, put)
    put("README.md", (source / "tools/package/DRIVER.md").read_bytes())
    imports = {}
    info = {
        "format": "pinch64-driver-package/v1",
        "target": TARGET, "commit": commit,
        "parallel_rdp_export": renderer,
        "native_source_sha256": identity["PINCH64_RDP_SOURCE"],
        "shader_bank_sha256": identity["PINCH64_RDP_SHADER_BANK"],
        "cargo_lock_sha256": player.sha256(source / "Cargo.lock"),
        "source_date_epoch": epoch,
        "rustc": rustc,
        "cargo": run(["cargo", "--version"], source, env).strip(),
        "commands": [tests, runner],
        "contract": "standalone native 1x, direct fixtures, reference CPU held at pending RDP output for guest tests",
        "fixtures": cases,
        "runtime_floor": imports,
    }
    if player.WINDOWS:
        crt = player.msvc_crt(os.environ)
        player.install_crt(crt, put)
        info.update(msvc_tools=os.environ["VCToolsVersion"].rstrip("\\"),
                    msvc_redist=crt.parent.parent.name,
                    windows_sdk=os.environ.get("WindowsSDKVersion", "unavailable").rstrip("\\"))
    else:
        info.update(cc=run(["cc", "--version"], source, env).splitlines()[0],
                    cxx=run(["c++", "--version"], source, env).splitlines()[0])
    for name, path in images.items():
        data = path.read_bytes()
        player.check_paths(data, roots)
        filename = name + SUFFIX
        put(filename, data)
        if not player.WINDOWS:
            (stage / filename).chmod(0o755)
        floor = libretro.runtime_floor(path)
        if not floor["needed"]:
            raise Failure(f"missing runtime dependencies for {name}")
        for lib in floor["needed"]:
            if player.MSVC_RUNTIME.fullmatch(lib) and not (stage / lib.lower()).is_file():
                raise Failure(f"missing runtime DLL {lib}")
        imports[filename] = floor
    check_fixtures(stage, cases)
    info["files"] = player.inventory(stage)
    put("MANIFEST.json", (json.dumps(info, indent=2, sort_keys=True) + "\n").encode())
    suffix = ".zip" if player.WINDOWS else ".tar.gz"
    archive = work / f"pinch64-driver-{libretro.PLATFORM}-{commit[:12]}{suffix}"
    player.archive(stage, player.inventory(stage), archive, epoch)
    return archive


def candidate(repo, work):
    if not (repo / libretro.SUBMODULE / ".git").exists():
        raise Failure(f"first run git submodule update --init {libretro.SUBMODULE}")
    commit = run(["git", "rev-parse", "--verify", "HEAD^{commit}"], repo).strip()
    renderer = run(["git", "rev-parse", f"{commit}:{libretro.SUBMODULE}"], repo).strip()
    epoch = int(run(["git", "show", "-s", "--format=%ct", commit], repo))
    work.mkdir(parents=True)
    source = work / "src"
    player.export(repo, commit, renderer, source)
    for name in ("rdp.py", "player.py", "libretro.py", "player_notices.py", "package_inputs.py",
                 "training.py"):
        if Path(__file__).with_name(name).read_text(encoding="utf-8") != (
            source / "tools/package" / name
        ).read_text(encoding="utf-8"):
            raise Failure(f"package with {name} from the selected commit")
    return build(source, work, commit, renderer, epoch)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="new build directory")
    args = parser.parse_args()
    if sys.platform not in ("linux", "win32"):
        parser.error("use native Linux x64 or Windows x64")
    try:
        archive = candidate(player.REPO, args.out.resolve())
        print(f"{player.sha256(archive)}  {archive.name}")
    except (Failure, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"driver package failed: {error}")


if __name__ == "__main__":
    main()
