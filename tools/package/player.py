#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build, package and verify the native x64 standalone player.

Usage: player.py [--revision REV] --out NEW_DIRECTORY [--tests] [--source] [--verify] [--pgo]
"""

import argparse
import gzip
import hashlib
import itertools
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import libretro
from package_inputs import Failure, build_variables, crates, metadata, run
from player_notices import PLAYER_LICENSE, notices, package

WINDOWS = sys.platform == "win32"
TARGET = "x86_64-pc-windows-msvc" if WINDOWS else "x86_64-unknown-linux-gnu"
PLAYER = "pinch64.exe" if WINDOWS else "bin/pinch64"
REPO = Path(__file__).resolve().parents[2]
PACKAGE_ARGS = ["-p", "pinch64-slint", "--no-default-features", "--features", "player"]
BUILD = ["cargo", "build", "--locked", "--release", *PACKAGE_ARGS, "--bin", "pinch64"]
# Profile-guided optimization trains on public images only: the generated
# benchmark images and a homebrew 3D scene, because the former draw nothing.
# No image needs a graphics device: the trainer discards the draws. The headless
# trainer shares the player's feature graph, so its core crates and their
# profile names match the player's.
TRAINER_ARGS = ["-p", "pinch64-headless", "--features", "pinch64-headless/rdp,pinch64-headless/native-rsp"]
TRAINING_FIELDS = 45
TRAINING_SCENE = "crates/pinch64-headless/tests/fixtures/libdragon-training/training.z64"
SCENE_FIELDS = 300
# Counts in hash-seeded tables and in Cranelift's own compiler vary between
# runs. Leave those functions unprofiled so the same source trains the same profile.
PROFILE_EXCLUDE = "cranelift|RandomState"
MSVC_RUNTIME = re.compile(
    r"(msvcp140(_1|_2|_atomic_wait|_codecvt_ids)?|vcruntime140(_1)?|concrt140)\.dll", re.I
)
MSVC_REQUIRED = ("vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll")


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def export(repo, commit, renderer, source):
    """Use local Git objects only, excluding edits, build output and private files."""
    for root, sha, dest in (
        (repo, commit, source),
        (repo / libretro.SUBMODULE, renderer, source / libretro.SUBMODULE),
    ):
        dest.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["tar", "-xf", "-"], cwd=dest, input=libretro.git_tar(root, sha), check=True
        )


def msvc_crt(environ):
    """Find the latest compatible x64 CRT, even when the default is another family."""
    tools = re.fullmatch(r"14\.((\d)\d*)\.\d+\\?", environ.get("VCToolsVersion", ""))
    redist = environ.get("VCToolsRedistDir", "").rstrip("\\/")
    if not tools or not redist:
        raise Failure("use an x64 MSVC developer shell with VCToolsVersion and VCToolsRedistDir")
    family = {"3": "143", "4": "143", "5": "145"}.get(tools[2])
    if not family:
        raise Failure(f"unknown Visual C++ runtime family for MSVC {tools[0]}")
    name = f"x64/Microsoft.VC{family}.CRT"
    found = {}
    parent = Path(redist).parent
    if parent.is_dir():
        for directory in parent.iterdir():
            version = re.fullmatch(r"14\.(\d+)\.\d+", directory.name)
            if version and int(version[1]) >= int(tools[1]) and (
                directory / name / "vcruntime140.dll"
            ).is_file():
                found[tuple(map(int, directory.name.split(".")))] = directory / name
    if not found:
        raise Failure(f"no Visual C++ redistributable 14.{tools[1]} or newer with {name}")
    return found[max(found)]


def install_crt(crt, put):
    components = []
    for path in sorted(crt.iterdir()):
        if not MSVC_RUNTIME.fullmatch(path.name):
            continue
        name = path.name.lower()
        data = path.read_bytes()
        put(name, data)
        components.append({
            "type": "library",
            "bom-ref": "microsoft:" + name,
            "name": name,
            "version": crt.parent.parent.name,
            "supplier": {"name": "Microsoft"},
            "licenses": [{"license": {"name": "Microsoft redistribution terms of Visual Studio"}}],
            "hashes": [{"alg": "SHA-256", "content": hashlib.sha256(data).hexdigest()}],
        })
    return components


def build_environment(work, epoch, offline, environ):
    """Keep Cargo, native builds and Slint settings under the release recipe."""
    env = build_variables(environ)
    for key in list(env):
        if re.fullmatch(
            r"SLINT_.*|SDL3?_.*|CL|_CL_|LINK|_LINK_|CMAKE(_.*)?"
            r"|(?:HOST_|TARGET_)?(?:CC|CXX|AR)(?:_[\w.-]+)?", key, re.I
        ):
            del env[key]
    for key in ("CARGO_BUILD_JOBS", "CMAKE_BUILD_PARALLEL_LEVEL"):
        if key in environ:
            env[key] = environ[key]
    home = Path(env.get("CARGO_HOME") or Path.home() / ".cargo").resolve()
    if offline:
        home = work / "cargo-home"
        home.mkdir()
        env["CARGO_NET_OFFLINE"] = "true"
    env.update(
        SOURCE_DATE_EPOCH=str(epoch),
        CARGO_HOME=str(home),
        CARGO_TARGET_DIR=str(work / "target"),
        CARGO_BUILD_BUILD_DIR=str(work / "target"),
    )
    if WINDOWS:
        # Use the developer shell's selected toolset for SDL too.
        env["CMAKE_GENERATOR"] = "Ninja"
    return env


def short_path(path):
    """The 8.3 form of an existing Windows path, or the path itself where the
    volume keeps none."""
    if sys.platform != "win32":
        return path
    import ctypes

    convert = ctypes.windll.kernel32.GetShortPathNameW
    size = convert(str(path), None, 0)
    name = ctypes.create_unicode_buffer(size)
    if not size or not convert(str(path), name, size):
        return path
    return Path(name.value)


# Crates from the registry that hold or compile C or C++.
NATIVE_CRATES = ("sdl3-src", "sdl3-sys", "aws-lc-sys")


def map_paths(env, source, registry, native_crates):
    """Give registry and vendor sources the same paths in the resulting image."""
    target, home = Path(env["CARGO_TARGET_DIR"]), Path(env["CARGO_HOME"])
    # rustc and GCC use the last matching prefix. This maps vendor/ before
    # its containing source tree, just like a versioned registry directory.
    roots = [(home, "/cargo"), (source, "/pinch64"), (target, "/target"), (registry, "/vendor")]
    rust = [f"--remap-path-prefix={path}={label}" for path, label in roots]
    if WINDOWS:
        rust += ["-Clink-arg=/Brepro", "-Clink-arg=/DEBUG:NONE"]
        # Trim disjoint roots. MSVC does not document which of two matching
        # ones it takes, and was seen to take the shorter. In particular SDL's
        # __FILE__ suffix must agree between registry/src/<index>/ and the
        # archive's vendor/. The build script of aws-lc-sys names its sources
        # by their 8.3 path, where the crate's own name depends on its
        # neighbors. So trim whole crates, both ways.
        native = [source / "crates", source / "third_party", target]
        native += dict.fromkeys(form for crate in native_crates for form in (crate, short_path(crate)))
        env["CL"] = subprocess.list2cmdline([f"/d1trimfile:{path}{os.sep}" for path in native])
        if len(env["CL"]) > 1024:
            raise Failure("use shorter Cargo and build paths for the MSVC CL limit")
    else:
        if any(c.isspace() for path, _ in roots for c in str(path)):
            raise Failure("use Cargo and build paths without whitespace")
        env["CFLAGS"] = env["CXXFLAGS"] = " ".join(
            f"-ffile-prefix-map={path}={label}" for path, label in roots
        )
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(rust)
    return roots


def check_paths(image, roots):
    """Check actual source strings, including mixed-case wide MSVC paths. Call
    it after the build, when every root exists and has its 8.3 form."""
    encodings = ["utf-8"]
    if WINDOWS:
        image = image.lower().replace(b"\\", b"/")
        encodings += ["utf-16-le"]
        if sys.platform == "win32":
            encodings += ["mbcs"]
    for path, label in [(form, label) for path, label in roots for form in (path, short_path(path))]:
        prefix = path.as_posix().rstrip("/") + "/"
        for encoding in encodings:
            key = prefix.encode(encoding, errors="replace")
            if WINDOWS:
                key = key.lower()
            if key in image:
                raise Failure(f"player contains a local source path for {label}")


def player_features(tree):
    """Validate the resolved target graph before claiming the delivery defaults."""
    nodes = {}
    for line in tree.splitlines():
        if not line:
            continue
        label, features = line.removesuffix(" (*)").split("|")
        name = label.split()[0]
        nodes.setdefault(name, set()).update(filter(None, features.split(",")))
    required = {
        "pinch64-slint": {"player"},
        "pinch64-player": set(),
        "pinch64-host": {"native-rsp", "rdp", "archive-content"},
        "pinch64-core": {"native-rsp"},
        "slint": {"backend-winit", "renderer-femtovg-wgpu", "renderer-software", "accessibility"},
        "i-slint-backend-winit": set(),
        "sdl3": {"build-from-source-static"},
        "sdl3-sys": {"link-static"},
        "dpi": {"std"},
        "rfd": set(),
    }
    for name, wanted in required.items():
        if name not in nodes or not wanted.issubset(nodes[name]):
            raise Failure(f"missing player dependency or required feature for {name}")
    forbidden = {
        "i-slint-backend-qt", "i-slint-backend-linuxkms", "i-slint-renderer-skia",
        "i-slint-backend-testing", "slint-interpreter", "i-slint-live-preview",
    }
    if nodes.keys() & forbidden or nodes["slint"] & {"backend-qt", "live-preview", "mcp"}:
        raise Failure("unexpected backend or development dependency in player")
    return {name: sorted(nodes[name]) for name in required}


def trainer(target):
    """The headless executable of a combined build. Both binaries are called
    pinch64, so the uplifted copy can be either one. Cargo warns about this
    collision (rust-lang/cargo#6313); the copy under build/ stays separate."""
    name = Path(PLAYER).name
    found = sorted((target / "release/build").glob(f"pinch64-headless/*/out/{name}"))
    if len(found) != 1:
        raise Failure(f"expected one headless trainer, found {len(found)}")
    return found[0]


def graph(source, env, args):
    """Each distinct feature set of every node in `cargo tree`, by package label."""
    nodes = {}
    tree = run(
        # Target crates only: host copies of a crate share its label and
        # would mask a feature change in the copy the profile applies to.
        ["cargo", "tree", "--frozen", *args, "-e", "normal,no-proc-macro", "--target", TARGET,
         "--prefix", "none", "-f", "{p}|{f}"],
        source, env,
    )
    for line in tree.splitlines():
        if line:
            label, features = line.removesuffix(" (*)").split("|")
            nodes.setdefault(label, set()).add(frozenset(filter(None, features.split(","))))
    return nodes


def check_trainer_graph(source, env):
    """A profile only applies to crates with the same features, and so the same
    symbol names, in the player and the combined training build."""
    alone = graph(source, env, PACKAGE_ARGS)
    combined = graph(source, env, PACKAGE_ARGS + TRAINER_ARGS)
    changed = sorted(label for label, features in alone.items() if combined.get(label) != features)
    if changed:
        raise Failure(f"training changes player crate features: {changed[0]}")


def drop_generated_targets(text):
    """Remove call targets without a name from a text profile.

    They are generated RSP code, which the profile tells apart by address. An
    allocator may or may not reuse the address of released code, so their grouping
    varies between runs. The compiler cannot use a target without a name."""
    def site(match):
        count, rows = int(match[1]), match[3].splitlines(keepends=True)
        kept = [row for row in rows if not row.startswith(b"** External Symbol **:")]
        if len(kept) == len(rows):
            return match[0]
        if count != len(rows):
            raise Failure("unexpected call targets in the training profile")
        return b"%d%s%s" % (len(kept), match[2], b"".join(kept))

    data = re.sub(rb"(?m)^(\d+)(\r?\n)((?:[^\r\n]+:\d+\r?\n)+)", site, text.read_bytes())
    if b"** External Symbol **" in data:
        raise Failure("unexpected call targets in the training profile")
    text.write_bytes(data)


def drop_unreached(text):
    """Remove functions that training never entered from a text profile.

    Their zero counts would have them built for size. Games reach many of them:
    training draws nothing and uses few of the console's features."""
    text.write_bytes(re.sub(
        rb"(?m)^[^#\r\n][^\r\n]*\r?\n# Func Hash:\r?\n\d+\r?\n# Num Counters:\r?\n\d+\r?\n"
        rb"# Counter Values:\r?\n(?:0\r?\n)+(?:#[^\r\n]*\r?\n(?:[^\r\n]+\r?\n)*)?\r?\n",
        b"", text.read_bytes()))


def train(source, work, env, offline):
    """Build an instrumented player and headless trainer in one feature graph,
    run the trainer on the public images and merge one profile."""
    tools = Path(run(["rustc", "--print", "sysroot"], source, env).strip())
    profdata = tools / "lib/rustlib" / TARGET / "bin" / (
        "llvm-profdata.exe" if WINDOWS else "llvm-profdata")
    if not profdata.is_file():
        raise Failure("profile-guided builds need: rustup component add llvm-tools-preview")
    check_trainer_graph(source, env)
    # Run-time engine overrides would change what the profile counts.
    clean = {k: v for k, v in env.items()
             if not k.upper().startswith("PINCH64_") and k.upper() != "LLVM_PROFILE_FILE"}
    target, raw, images = work / "pgo-target", work / "pgo-raw", work / "pgo-images"
    for directory in (raw, images):
        directory.mkdir()
    instrumented = dict(clean, CARGO_TARGET_DIR=str(target), CARGO_BUILD_BUILD_DIR=str(target))
    instrumented["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(
        filter(None, [env.get("CARGO_ENCODED_RUSTFLAGS"), f"-Cprofile-generate={raw}"])
    )
    command = BUILD + TRAINER_ARGS
    subprocess.run(command + (["--offline"] if offline else []), cwd=source,
                   env=instrumented, check=True)
    headless = trainer(target)
    run([sys.executable, "-I", str(source / "tools/bench/roms.py"), str(images)], source, clean)
    inputs = sorted(images.glob("*.z64"))
    if not inputs:
        raise Failure("no generated training images")
    scene = images / Path(TRAINING_SCENE).name
    shutil.copyfile(source / TRAINING_SCENE, scene)
    inputs.append(scene)
    profiles = []
    for image in inputs:
        # Argument parsing counts follow the path length, so pass the image by
        # name from its directory: the build and verify trees differ.
        fields = SCENE_FIELDS if image == scene else TRAINING_FIELDS
        # Games run on the fast engine and rooms on the exact one.
        for engine, options in (("fast", ["--fast"]), ("exact", [])):
            profile = raw / f"{image.stem}-{engine}.profraw"
            report = run([str(headless), "cartridge", "run", "--format", "json", "--discard-draws",
                          *options, "--fields", str(fields), "--memory", "0:4194304", image.name],
                         images, dict(clean, LLVM_PROFILE_FILE=str(profile)))
            if not profile.is_file():
                raise Failure(f"training wrote no {engine} profile for {image.name}")
            if image == scene and json.loads(report).get("engine", "exact") != engine:
                raise Failure(f"the training scene did not run on the {engine} engine")
            profiles.append(str(profile))
    # Indexed profiles keep the instrumented binary's build ID, which follows
    # the build path. The text form holds only names and counts: digest that.
    text, merged = work / "player.proftext", work / "player.profdata"
    # Merge in input order. Parallel merges can group calls to generated
    # RSP code differently depending on how many CPUs are available.
    run([str(profdata), "merge", "--text", "--num-threads=1", f"--no-function={PROFILE_EXCLUDE}",
         "-o", str(text), *profiles], source, clean)
    drop_generated_targets(text)
    drop_unreached(text)
    run([str(profdata), "merge", "-o", str(merged), str(text)], source, clean)
    # The instrumented build is a second full release tree. Keep only the profile.
    for directory in (target, raw):
        shutil.rmtree(directory)
    return merged, {
        "inputs": [image.name for image in inputs],
        "engines": ["fast", "exact"],
        "fields": TRAINING_FIELDS,
        "scene_fields": SCENE_FIELDS,
        "excluded": PROFILE_EXCLUDE,
        "trainer": libretro.command_line(command),
        "llvm_profdata": next(
            (line.strip() for line in run([str(profdata), "--version"], source, clean).splitlines()
             if "LLVM version" in line), "unknown"),
        "profile_text_sha256": sha256(text),
    }


def build(source, work, commit, renderer, epoch, offline, pgo=False):
    env = build_environment(work, epoch, offline, os.environ)
    if run(["rustc", "--print", "host-tuple"], source, env).strip() != TARGET:
        raise Failure(f"expected a native {TARGET} toolchain")
    packages = metadata(
        source, env, "--filter-platform", TARGET, "--features", "pinch64-slint/player"
    )
    registry = package(packages, "sdl3-src")[1].parent
    if offline:
        vendor = (source / "vendor").resolve()
        for pkg in packages:
            if pkg["source"] and Path(pkg["manifest_path"]).resolve().parent.parent != vendor:
                raise Failure(f"{pkg['name']} must come from the archived vendor directory")
    roots = map_paths(env, source, registry, [package(packages, name)[1] for name in NATIVE_CRATES])
    features = player_features(run(
        ["cargo", "tree", "--frozen", *PACKAGE_ARGS, "-e", "normal,no-proc-macro",
         "--target", TARGET, "--prefix", "none", "-f", "{p}|{f}"],
        source, env,
    ))
    linked = crates(source, env, TARGET, PACKAGE_ARGS, packages)
    slint = package(packages, "slint")[0]
    if any(name.startswith("i-slint-") and version != slint for (name, version), _ in linked):
        raise Failure("mismatched Slint component versions")

    def version(*cmd):
        return run(list(cmd), source, env).splitlines()[0].strip()

    training = None
    if pgo:
        profile, training = train(source, work, env, offline)
        env["CARGO_ENCODED_RUSTFLAGS"] += f"\x1f-Cprofile-use={profile}"
    else:
        # Pull requests build without a profile. Still refuse a manifest that
        # would stop the next candidate from training.
        check_trainer_graph(source, env)
    # No --target. On the native host, remaps then reach proc macros too.
    command = BUILD + (["--offline"] if offline else [])
    subprocess.run(command, cwd=source, env=env, check=True)
    player = work / "target/release" / Path(PLAYER).name
    image = player.read_bytes()
    check_paths(image, roots)
    recipe = {
        name: sha256(Path(__file__).with_name(name))
        for name in ("player.py", "player_notices.py", "libretro.py", "package_inputs.py")
    }
    recipe["PLAYER.md"] = sha256(source / "tools/package/PLAYER.md")
    info = {
        "format": "pinch64-player-candidate/v1",
        "commit": commit,
        "parallel_rdp_export": renderer,
        "source_date_epoch": epoch,
        "recipe_sha256": recipe,
        "target": TARGET,
        "player": PLAYER,
        "license": PLAYER_LICENSE,
        "cpu": "reference",
        "native_rsp_default": True,
        "features": features,
        "slint": slint,
        "cargo_command": libretro.command_line(BUILD),
        "source_paths": "rustc roots remapped to /pinch64, /target, /cargo and /vendor",
        "rustc": version("rustc", "--version"),
        "cargo": version("cargo", "--version"),
        "cmake": version("cmake", "--version"),
        "python": platform.python_version(),
        "zlib": zlib.ZLIB_RUNTIME_VERSION,
        "runtime_floor": libretro.runtime_floor(player),
    }
    if training:
        info["profile_guided"] = training
    stage = work / "stage"
    stage.mkdir()

    def put(name, data):
        if not data:
            raise Failure(f"empty package file: {name}")
        path = stage / name
        path.parent.mkdir(exist_ok=True, parents=True)
        with path.open("xb") as file:
            file.write(data)

    put(PLAYER, image)
    microsoft = []
    if WINDOWS:
        crt = msvc_crt(os.environ)
        microsoft = install_crt(crt, put)
        info.update(
            msvc_tools=os.environ["VCToolsVersion"].rstrip("\\"),
            msvc_redist=crt.parent.parent.name,
            windows_sdk=os.environ.get("WindowsSDKVersion", "unavailable").rstrip("\\"),
            ninja=version("ninja", "--version"),
            ldflags="/Brepro /DEBUG:NONE",
        )
        info["source_paths"] += ", native paths trimmed by cl /d1trimfile"
    else:
        (stage / PLAYER).chmod(0o755)
        info.update(cc=version("cc", "--version"), cxx=version("c++", "--version"))
        info["source_paths"] += ", native paths mapped with -ffile-prefix-map"
    check_runtime(stage, info["runtime_floor"]["needed"])
    notices(source, env, info, packages, linked, microsoft, hashlib.sha256(image).hexdigest(), put)
    return pack(work, info), env


def check_runtime(stage, imports):
    expected = [PLAYER]
    if WINDOWS:
        expected += list(MSVC_REQUIRED)
    if not imports:
        raise Failure("could not identify runtime dependencies")
    for name in imports:
        lowered = name.lower()
        if lowered.startswith(("libqt", "qt5", "qt6", "libsdl3", "sdl3")):
            raise Failure(f"unexpected dynamic dependency: {name}")
        if WINDOWS and lowered.startswith(("vcruntime", "msvcp", "concrt")):
            expected.append(lowered)
    for name in expected:
        path = stage / name
        if not path.is_file() or not path.stat().st_size:
            raise Failure(f"missing or empty runtime file: {name}")
    if not WINDOWS and not os.access(stage / PLAYER, os.X_OK):
        raise Failure(f"{PLAYER} is not executable")


def inventory(stage):
    """Scan all files without silently skipping errors, symlinks or junctions."""
    files = {}

    def visit(directory):
        for path in sorted(directory.iterdir()):
            attrs = path.lstat()
            mode = attrs.st_mode
            name = path.relative_to(stage).as_posix()
            if getattr(attrs, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
                raise Failure(f"unexpected Windows link: {name}")
            if stat.S_ISDIR(mode):
                visit(path)
            elif stat.S_ISREG(mode):
                entry = {"sha256": sha256(path), "size": attrs.st_size}
                if not WINDOWS:
                    entry["executable"] = bool(mode & stat.S_IXUSR)
                files[name] = entry
            else:
                raise Failure(f"unexpected file type: {name}")

    visit(stage)
    return files


def archive(stage, entries, out, epoch):
    if WINDOWS:
        libretro.archive(stage, out, epoch)
        return
    with out.open("xb") as raw, gzip.GzipFile(
        filename="", mode="wb", fileobj=raw, mtime=epoch, compresslevel=5
    ) as data:
        with tarfile.open(fileobj=data, mode="w|") as tar:
            for name, entry in sorted(entries.items()):
                item = tarfile.TarInfo(name)
                item.mtime = epoch
                item.mode = 0o755 if entry["executable"] else 0o644
                item.size = entry["size"]
                with (stage / name).open("rb") as file:
                    tar.addfile(item, file)


def differing_text(first, second, limit=20):
    """Text that only one of two images holds, likely paths first, to explain
    why they differ."""
    texts = [set(re.findall(rb"[ -~]{8,}", image)) for image in (first, second)]

    def rank(text):
        return not re.search(rb"[\w.~-]{3,}[/\\][\w.~-]{3,}", text), text

    return [sorted(one - other, key=rank)[:limit] for one, other in (texts, reversed(texts))]


def compare_entries(expected, found):
    # Report an altered payload before the changed metadata digest it causes.
    names = expected.keys() | found.keys()
    for name in sorted(names, key=lambda n: (n in ("MANIFEST.json", "SBOM.cdx.json"), n)):
        if found.get(name) != expected.get(name):
            raise Failure(f"archive mismatch: {name}")


def differing_json_fields(first, second, path=""):
    """Yield JSON Pointer paths without printing either value."""
    if type(first) is not type(second):
        yield path or "<root>"
    elif isinstance(first, dict):
        for key in sorted(first.keys() | second.keys()):
            child = path + "/" + key.replace("~", "~0").replace("/", "~1")
            if key not in first or key not in second:
                yield child
            else:
                yield from differing_json_fields(first[key], second[key], child)
    elif isinstance(first, list):
        if len(first) != len(second):
            yield path or "<root>"
        else:
            for i, (left, right) in enumerate(zip(first, second)):
                yield from differing_json_fields(left, right, f"{path}/{i}")
    elif first != second:
        yield path or "<root>"


def report_metadata_differences(first, second, expected, found):
    """Explain generated metadata mismatches, never accept a different archive."""
    for name in ("MANIFEST.json", "SBOM.cdx.json"):
        if expected.get(name) == found.get(name):
            continue
        try:
            left, right = (json.loads((tree / name).read_bytes()) for tree in (first, second))
            fields = list(itertools.islice(differing_json_fields(left, right), 21))
        except (OSError, ValueError, RecursionError):
            print(f"{name}: could not compare structured metadata", flush=True)
            continue
        for field in fields[:20]:
            print(f"{name}: differing field {json.dumps(field)}", flush=True)
        if len(fields) > 20:
            print(f"{name}: additional differing fields omitted", flush=True)
        elif not fields:
            print(f"{name}: parsed values match; bytes or file metadata differ", flush=True)


def pack(work, info):
    """Only give the archive its candidate name after verifying every extracted byte."""
    stage = work / "stage"
    files = inventory(stage)
    required = {PLAYER, "LICENSE", "COPYING.md", "PLAYER.md", "THIRD_PARTY.md", "SBOM.cdx.json"}
    if WINDOWS:
        required.update(MSVC_REQUIRED)
    for name in sorted(required):
        if name not in files or not files[name]["size"]:
            raise Failure(f"missing or empty package file: {name}")
    if not WINDOWS and not files[PLAYER]["executable"]:
        raise Failure(f"{PLAYER} is not executable")
    for name in files:
        if not files[name]["size"]:
            raise Failure(f"empty package file: {name}")
        if name not in required and not name.startswith("licenses/") and not (
            WINDOWS and MSVC_RUNTIME.fullmatch(name)
        ):
            raise Failure(f"unexpected package file: {name}")
    info["files"] = files
    data = (json.dumps(info, indent=2) + "\n").encode()
    with (stage / "MANIFEST.json").open("xb") as manifest:
        manifest.write(data)
    entries = dict(files)
    entries["MANIFEST.json"] = {"sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}
    if not WINDOWS:
        entries["MANIFEST.json"]["executable"] = False

    suffix = ".zip" if WINDOWS else ".tar.gz"
    pending = work / ("pending" + suffix)
    archive(stage, entries, pending, info["source_date_epoch"])
    check = work / "unpacked"
    check.mkdir()
    subprocess.run(["cmake", "-E", "tar", "xf", pending], cwd=check, check=True)
    compare_entries(entries, inventory(check))
    path = work / f"pinch64-player-{info['commit'][:12]}-{TARGET}{suffix}"
    pending.rename(path)
    print(f"{sha256(path)}  {path.name}")
    print(f"{entries[PLAYER]['sha256']}  {PLAYER}")
    print(f"{len(entries)} entries checked against {info['commit']}", flush=True)
    return path


TESTS = (
    "surface_tests::desktop_controls_on_the_semantic_backend",
    "app::room::tests::closing_a_room_waits_for_a_save_or_confirmation",
    "player::progress_tests::keyboard_changes_need_home_or_a_paused_game",
    "player::tests::save_recommendation_does_not_mount_a_shared_profile_card",
    "progress::tests::card_recovery::numbered_restore_keeps_its_slot_and_cold_loads_the_selected_raw_card",
    "progress::tests::card_import_refuses_cartridge_progress_with_the_same_capacity",
)


def test_candidate(source, env):
    """Run the service and generated UI cases after archiving the production binary."""
    command = [
        "cargo", "test", "--locked", "--release", *PACKAGE_ARGS, "-p", "pinch64-player",
        "--lib", "--bins", "--", "--format", "pretty", "--color", "never",
    ]
    testing = dict(env, SLINT_EMIT_DEBUG_INFO="1", SDL_AUDIO_DRIVER="dummy")
    result = subprocess.run(
        command, cwd=source, env=testing, stdout=subprocess.PIPE, text=True, encoding="utf-8"
    )
    print(result.stdout, end="", flush=True)
    result.check_returncode()
    for case in TESTS:
        if result.stdout.splitlines().count(f"test {case} ... ok") != 1:
            raise Failure(f"Expected one passing result for {case}")


def candidate(repo, revision, work, with_source, verify, tests=False, pgo=False):
    if not (repo / libretro.SUBMODULE / ".git").exists():
        raise Failure(f"first run git submodule update --init {libretro.SUBMODULE}")
    commit = run(
        ["git", "rev-parse", "--verify", "--end-of-options", revision + "^{commit}"], repo
    ).strip()
    renderer = run(["git", "rev-parse", f"{commit}:{libretro.SUBMODULE}"], repo).strip()
    epoch = int(run(["git", "show", "-s", "--format=%ct", commit], repo))
    work.mkdir(parents=True)
    source = work / "src"
    export(repo, commit, renderer, source)
    first, env = build(source, work, commit, renderer, epoch, offline=False, pgo=pgo)
    if tests:
        test_candidate(source, env)
    if with_source:
        source_out, digest, _ = libretro.write_source(
            repo, source, env, commit, renderer, epoch, work, work
        )
        print(f"{digest}  {source_out.name}", flush=True)
    if verify:
        other = work / "verify"
        other.mkdir()
        if with_source:
            root = libretro.unpack(source_out, other / "input")
            root.rename(other / "src")
        else:
            export(repo, commit, renderer, other / "src")
        second, _ = build(
            other / "src", other, commit, renderer, epoch, offline=with_source, pgo=pgo
        )
        if sha256(first) != sha256(second):
            images = [(tree / "unpacked" / PLAYER).read_bytes() for tree in (work, other)]
            for which, texts in zip(("first", "second"), differing_text(*images)):
                for text in texts:
                    print(f"only in the {which} player: {text.decode()[:200]}", flush=True)
            left, right = work / "unpacked", other / "unpacked"
            expected, found = inventory(left), inventory(right)
            # Keep the strict byte/inventory comparator and its original error.
            # Explain metadata in addition, including SBOM when the manifest is
            # the first mismatch. No metadata is rewritten or normalized.
            report_metadata_differences(left, right, expected, found)
            compare_entries(expected, found)
            raise Failure(f"second archive differs from {first.name}")
        if with_source:
            inputs = libretro.source_digest(source_out, commit, renderer)
            receipt = first.with_name(first.name + ".source-sha256")
            receipt.write_bytes(f"{sha256(first)} {inputs}\n".encode())
            print(f"Verified source files SHA-256 {inputs}", flush=True)
        origin = "offline from the source archive" if with_source else "under another path"
        print(f"verified: a second build {origin} is byte-identical to {first.name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--revision", default="HEAD", help="committed Pinch64 revision")
    parser.add_argument("--out", type=Path, required=True, help="new directory for the entire build")
    parser.add_argument("--tests", action="store_true", help="test the service and compiled UI")
    parser.add_argument("--source", action="store_true", help="also write the corresponding source")
    parser.add_argument(
        "--verify", action="store_true",
        help="rebuild under another path and require identical bytes, offline from the "
        "source archive when --source is given",
    )
    parser.add_argument(
        "--pgo", action="store_true",
        help="optimize with a profile trained on public benchmark images and a 3D scene",
    )
    args = parser.parse_args()
    if not WINDOWS and not sys.platform.startswith("linux"):
        parser.error("use Linux or Windows x64")
    try:
        candidate(
            REPO, args.revision, args.out.resolve(), args.source, args.verify, args.tests,
            args.pgo,
        )
    except (Failure, OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        print(f"player.py: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
