# SPDX-License-Identifier: GPL-3.0-or-later
"""Profile training shared by the standalone player and the libretro core."""

import hashlib
import json
import re
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

from package_inputs import Failure, run

WINDOWS = sys.platform == "win32"
TARGET = "x86_64-pc-windows-msvc" if WINDOWS else "x86_64-unknown-linux-gnu"
TRAINER = "pinch64.exe" if WINDOWS else "pinch64"
# Training runs public images only: the generated
# benchmark images and a homebrew 3D scene, because the former draw nothing.
# No image needs a graphics device: the trainer discards the draws. The headless
# trainer shares the package's feature graph, so its core crates and their
# profile names match the package's.
TRAINER_ARGS = ["-p", "pinch64-headless", "--features", "pinch64-headless/rdp,pinch64-headless/native-rsp"]
TRAINING_FIELDS = 45
TRAINING_SCENE = "crates/pinch64-headless/tests/fixtures/libdragon-training/training.z64"
SCENE_FIELDS = 300
# Counts in hash-seeded tables and in Cranelift's own compiler vary between
# runs. Leave those functions unprofiled so the same source trains the same profile.
PROFILE_EXCLUDE = "cranelift|RandomState"


def command_line(args):
    """A command line for the host's shell."""
    return subprocess.list2cmdline(args) if WINDOWS else shlex.join(args)


def trainer(target):
    """The headless executable of a combined build. The player's binary is also
    called pinch64, so the uplifted copy can be either one. Cargo warns about this
    collision (rust-lang/cargo#6313); the copy under build/ stays separate."""
    found = sorted((target / "release/build").glob(f"pinch64-headless/*/out/{TRAINER}"))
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


def check_trainer_graph(source, env, package_args):
    """A profile only applies to crates with the same features, and so the same
    symbol names, in the package and the combined training build."""
    alone = graph(source, env, package_args)
    combined = graph(source, env, package_args + TRAINER_ARGS)
    changed = sorted(label for label, features in alone.items() if combined.get(label) != features)
    if changed:
        raise Failure(f"training changes package crate features: {changed[0]}")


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


def add_flag(env, flag):
    """`env` with one more compiler flag, in the variable that holds the others.
    Cargo reads only the encoded one where both are set."""
    encoded = "CARGO_ENCODED_RUSTFLAGS"
    name, separator = (encoded, "\x1f") if encoded in env else ("RUSTFLAGS", " ")
    return {**env, name: separator.join(filter(None, [env.get(name), flag]))}


def train(source, work, env, offline, build, package_args):
    """Build an instrumented package and headless trainer in one feature graph,
    run the trainer on the public images and merge one profile. `build` is the
    package's Cargo command and `package_args` select its crate and features.
    Returns `env` with the profile in use, and the training record."""
    tools = Path(run(["rustc", "--print", "sysroot"], source, env).strip())
    profdata = tools / "lib/rustlib" / TARGET / "bin" / (
        "llvm-profdata.exe" if WINDOWS else "llvm-profdata")
    if not profdata.is_file():
        raise Failure("profile-guided builds need: rustup component add llvm-tools-preview")
    check_trainer_graph(source, env, package_args)
    # Run-time engine overrides would change what the profile counts.
    clean = {k: v for k, v in env.items()
             if not k.upper().startswith("PINCH64_") and k.upper() != "LLVM_PROFILE_FILE"}
    target, raw, images = work / "pgo-target", work / "pgo-raw", work / "pgo-images"
    for directory in (raw, images):
        directory.mkdir()
    instrumented = dict(clean, CARGO_TARGET_DIR=str(target), CARGO_BUILD_BUILD_DIR=str(target))
    instrumented = add_flag(instrumented, f"-Cprofile-generate={raw}")
    command = build + TRAINER_ARGS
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
    text, merged = work / "training.proftext", work / "training.profdata"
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
    return add_flag(env, f"-Cprofile-use={merged}"), {
        "inputs": [image.name for image in inputs],
        "engines": ["fast", "exact"],
        "fields": TRAINING_FIELDS,
        "scene_fields": SCENE_FIELDS,
        "excluded": PROFILE_EXCLUDE,
        "trainer": command_line(command),
        "llvm_profdata": next(
            (line.strip() for line in run([str(profdata), "--version"], source, clean).splitlines()
             if "LLVM version" in line), "unknown"),
        "profile_text_sha256": hashlib.sha256(text.read_bytes()).hexdigest(),
    }
