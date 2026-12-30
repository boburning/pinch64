# SPDX-License-Identifier: GPL-3.0-or-later
"""The shared profile training without a toolchain or a graphics device."""

import hashlib
import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import training

PACKAGE_ARGS = ["-p", "pinch64-slint", "--no-default-features", "--features", "player"]
BUILD = ["cargo", "build", "--locked", "--release", *PACKAGE_ARGS]
TREE = """\
pinch64-slint v0.1.0 (/src/crates/pinch64-slint)|player
pinch64-core v0.1.0 (/src/crates/pinch64-core)|native-rsp (*)
dpi v0.1.2|default,std
"""


class ProfileGuided(unittest.TestCase):
    """Training builds one feature graph and runs only public images."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.source = self.root / "src"
        self.sysroot = self.root / "toolchain"
        name = "llvm-profdata.exe" if training.WINDOWS else "llvm-profdata"
        self.write(Path("src") / training.TRAINING_SCENE, b"scene")
        self.profdata = self.write(f"toolchain/lib/rustlib/{training.TARGET}/bin/{name}")
        self.env = {"CARGO_ENCODED_RUSTFLAGS": "--remap-path-prefix=/a=/b", "PATH": "x",
                    "PINCH64_NATIVE_RSP": "0", "llvm_profile_file": "elsewhere"}
        self.commands = []
        self.directories = {}

    def write(self, name, data=b"data"):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return path

    def train(self, work=None, offline=False):
        return training.train(
            self.source, work or self.root, self.env, offline, BUILD, PACKAGE_ARGS)

    def fake_run(self, images=("b", "a"), profiles=True, combined=None, fast=True):
        def run(cmd, cwd=None, env=None):
            self.commands.append((cmd, env))
            self.directories[tuple(cmd)] = cwd
            if cmd[:2] == ["cargo", "tree"]:
                if "pinch64-headless" in cmd:
                    return combined if combined is not None else (
                        TREE + "pinch64-headless v0.1.0 (/src/crates/pinch64-headless)|rdp\n")
                return TREE
            if cmd[:2] == ["rustc", "--print"]:
                return f"{self.sysroot}\n"
            if cmd[1:3] == ["-I", str(self.source / "tools/bench/roms.py")]:
                for image in images:
                    self.write(Path(cmd[3]) / f"{image}.z64")
            elif cmd[1:3] == ["cartridge", "run"] and profiles:
                Path(env["LLVM_PROFILE_FILE"]).write_bytes(b"raw")
                return json.dumps({"engine": "fast"} if "--fast" in cmd and fast else {})
            elif cmd[1:2] == ["merge"]:
                Path(cmd[cmd.index("-o") + 1]).write_bytes(
                    b"merged\nunreached\n# Func Hash:\n7\n# Num Counters:\n1\n"
                    b"# Counter Values:\n0\n\n")
            elif cmd[1:2] == ["--version"]:
                return "LLVM (http://llvm.org/):\n  LLVM version 23.1.5-rust\n"
            return ""
        return run

    def built(self, cmd, cwd, env, check):
        suffix = ".exe" if training.WINDOWS else ""
        self.write(Path(env["CARGO_TARGET_DIR"]) / "release" / (training.TRAINER + suffix))
        self.commands.append((cmd, env))

    def test_trainer_shares_the_package_graph_and_profile_is_ordered_and_filtered(self):
        with patch.object(training, "run", side_effect=self.fake_run()), \
                patch.object(subprocess, "run", side_effect=self.built):
            used, info = self.train(offline=True)
        build, build_env = next((c, e) for c, e in self.commands if c[:2] == ["cargo", "build"])
        # Every selected package shapes the features, but only the trainer is built.
        self.assertEqual(build, BUILD + training.TRAINER_ARGS + ["--bin", "pinch64-trainer", "--offline"])
        # Cargo refuses the trainer without its feature.
        self.assertIn("pinch64-headless/trainer", build[build.index("pinch64-headless") + 2].split(","))
        self.assertEqual(self.env["CARGO_ENCODED_RUSTFLAGS"], "--remap-path-prefix=/a=/b")
        for cmd, env in self.commands:
            if cmd[:2] not in (["rustc", "--print"], ["cargo", "tree"]):
                self.assertNotIn("PINCH64_NATIVE_RSP", env)
                self.assertNotEqual(env.get("llvm_profile_file"), "elsewhere")
        self.assertFalse((self.root / "pgo-target").exists())
        self.assertFalse((self.root / "pgo-raw").exists())
        flags = build_env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
        self.assertEqual(flags, ["--remap-path-prefix=/a=/b",
                                 f"-Cprofile-generate={self.root / 'pgo-raw'}"])
        self.assertEqual(Path(build_env["CARGO_TARGET_DIR"]), self.root / "pgo-target")
        self.assertNotIn("LLVM_PROFILE_FILE", self.env)
        runs = [(c, e) for c, e in self.commands if c[1:3] == ["cartridge", "run"]]
        # A bare name from the image directory: argument parsing counts follow
        # the path length, which differs between the build and verify trees.
        self.assertEqual([(c[-1], "--fast" in c) for c, _ in runs], [
            (image, fast) for image in ("a.z64", "b.z64", "training.z64") for fast in (True, False)])
        self.assertEqual((self.root / "pgo-images/training.z64").read_bytes(), b"scene")
        self.assertEqual([c[c.index("--fields") + 1] for c, _ in runs],
                         [str(n) for n in (45, 45, 45, 45, training.SCENE_FIELDS, training.SCENE_FIELDS)])
        for cmd, _ in runs:
            self.assertEqual(self.directories[tuple(cmd)], self.root / "pgo-images")
        for cmd, env in runs:
            self.assertEqual(Path(cmd[0]).stem, "pinch64-trainer")
            # Hosted Windows runners have no Vulkan device.
            self.assertNotIn("--render", cmd)
            self.assertIn("--discard-draws", cmd)
        merge, index = [c for c, _ in self.commands if c[1:2] == ["merge"]]
        self.assertEqual(merge[0], str(self.profdata))
        self.assertIn("--text", merge)
        self.assertIn("--num-threads=1", merge)
        exclude = next(a for a in merge if a.startswith("--no-function="))
        self.assertEqual(exclude, "--no-function=cranelift|RandomState")
        self.assertEqual([Path(f).name for f in merge[merge.index("-o") + 2:]],
                         [f"{image}-{engine}.profraw" for image in ("a", "b", "training")
                          for engine in ("fast", "exact")])
        text, merged = self.root / "training.proftext", self.root / "training.profdata"
        self.assertEqual(index[1:], ["merge", "-o", str(merged), str(text)])
        # The package then builds in its own environment with only the profile added.
        self.assertEqual(used, {**self.env, "CARGO_ENCODED_RUSTFLAGS":
                                f"--remap-path-prefix=/a=/b\x1f-Cprofile-use={merged}"})
        self.assertEqual(info["inputs"], ["a.z64", "b.z64", "training.z64"])
        self.assertEqual(info["profile_text_sha256"], hashlib.sha256(b"merged\n").hexdigest())
        self.assertEqual(info["llvm_profdata"], "LLVM version 23.1.5-rust")
        # The source-archive rebuild is offline; its manifest must still match.
        with tempfile.TemporaryDirectory() as other, \
                patch.object(training, "run", side_effect=self.fake_run()), \
                patch.object(subprocess, "run", side_effect=self.built):
            self.assertEqual(self.train(Path(other))[1], info)

    def test_training_drops_only_calls_into_generated_code(self):
        # Two runs of the same work: the second reused the address of released code.
        profile = (
            b"run\n# Func Hash:\n7\n# Num Counters:\n1\n# Counter Values:\n90\n"
            b"# Num Value Kinds:\n1\n# ValueKind = IPVK_IndirectCallTarget:\n0\n"
            b"# NumValueSites:\n3\n%s2\nfile.rs:named:5\nother:1\n0\n\n"
        )
        external = b"** External Symbol **:"
        first = b"3\nnamed:70\n" + external + b"12\n" + external + b"8\n"
        second = b"2\nnamed:70\n" + external + b"20\n"
        expected = profile % b"1\nnamed:70\n"
        path = self.root / "training.proftext"
        for site in (first, second):
            for newline in (b"\n", b"\r\n"):
                path.write_bytes((profile % site).replace(b"\n", newline))
                training.drop_generated_targets(path)
                self.assertEqual(path.read_bytes(), expected.replace(b"\n", newline))
        for broken in (b"4" + second[1:], b"** External Symbol **:3\n"):
            path.write_bytes(profile % broken)
            with self.assertRaises(training.Failure):
                training.drop_generated_targets(path)

    def test_training_drops_functions_it_never_entered(self):
        def function(name, *counts, values=b""):
            return b"%s\n# Func Hash:\n7\n# Num Counters:\n%d\n# Counter Values:\n%s%s\n" % (
                name, len(counts), b"".join(b"%d\n" % n for n in counts), values)

        calls = (b"# Num Value Kinds:\n1\n# ValueKind = IPVK_IndirectCallTarget:\n0\n"
                 b"# NumValueSites:\n1\n%s")
        header = b"# IR level Instrumentation Flag\n:ir\n"
        entered = [function(b"file.rs:entered", 0, 0, 3), function(b"early", 5, 0),
                   function(b"calls", 0, 2, values=calls % b"1\nnamed:2\n")]
        unreached = [function(b"first", 0), function(b"file.rs:cold", 0, 0),
                     function(b"site", 0, values=calls % b"0\n")]
        path = self.root / "training.proftext"
        for newline in (b"\n", b"\r\n"):
            mixed = [f for pair in zip(unreached, entered) for f in pair] + unreached[1:]
            path.write_bytes((header + b"".join(mixed)).replace(b"\n", newline))
            training.drop_unreached(path)
            self.assertEqual(path.read_bytes(),
                             (header + b"".join(entered)).replace(b"\n", newline))

    def test_training_refuses_a_graph_that_changes_package_features(self):
        changed = TREE.replace("native-rsp (*)", "native-rsp,rdp-output-window") + \
            "pinch64-headless v0.1.0 (/src/crates/pinch64-headless)|rdp\n"
        with patch.object(training, "run", side_effect=self.fake_run(combined=changed)), \
                patch.object(subprocess, "run") as command:
            with self.assertRaisesRegex(training.Failure, "changes package crate features: pinch64-core"):
                self.train()
            command.assert_not_called()
        # Two copies of one crate whose features merely move between them.
        twice = "dpi v0.1.2|default\ndpi v0.1.2|std\n"
        moved = "dpi v0.1.2|default,std\ndpi v0.1.2|std\n"
        with patch.object(training, "run", side_effect=lambda cmd, *a, **k: (
                moved if "pinch64-headless" in cmd else twice)):
            with self.assertRaisesRegex(training.Failure, "dpi"):
                training.check_trainer_graph(self.source, self.env, PACKAGE_ARGS)

    def test_missing_tools_trainer_images_or_profiles_fail(self):
        cases = {
            "no generated training images": dict(images=()),
            "training wrote no fast profile": dict(profiles=False),
            "did not run on the fast engine": dict(fast=False),
        }
        for message, options in cases.items():
            with self.subTest(message), tempfile.TemporaryDirectory() as work, \
                    patch.object(training, "run", side_effect=self.fake_run(**options)), \
                    patch.object(subprocess, "run", side_effect=self.built):
                with self.assertRaisesRegex(training.Failure, message):
                    self.train(Path(work))
        with patch.object(training, "run", side_effect=self.fake_run()), \
                patch.object(subprocess, "run"):
            with self.assertRaisesRegex(training.Failure, "wrote no headless trainer"):
                self.train()
        self.profdata.unlink()
        with patch.object(training, "run", side_effect=self.fake_run()), \
                patch.object(subprocess, "run") as command:
            with self.assertRaisesRegex(training.Failure, "llvm-tools-preview"):
                self.train(self.root / "other")
            command.assert_not_called()

    def test_a_flag_joins_the_variable_that_holds_the_others(self):
        # Cargo ignores RUSTFLAGS where the encoded variable is set, so a flag
        # in the wrong one would drop the path maps or the profile.
        self.assertEqual(training.add_flag({"RUSTFLAGS": "-a -b"}, "-c"), {"RUSTFLAGS": "-a -b -c"})
        self.assertEqual(training.add_flag({"CARGO_ENCODED_RUSTFLAGS": "-a"}, "-c"),
                         {"CARGO_ENCODED_RUSTFLAGS": "-a\x1f-c"})


if __name__ == "__main__":
    unittest.main()
