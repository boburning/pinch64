# SPDX-License-Identifier: GPL-3.0-or-later
"""Standalone player package contracts without a toolchain, SDK or display."""

import contextlib
import hashlib
import io
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path, PureWindowsPath
from unittest.mock import patch

import libretro
import package_inputs
import player
import player_notices


TREE = """\
pinch64-slint v0.1.0 (/src/crates/pinch64-slint)|player
pinch64-player v0.1.0 (/src/crates/pinch64-player)|
pinch64-host v0.1.0 (/src/crates/pinch64-host)|rdp,archive-content,native-rsp
pinch64-core v0.1.0 (/src/crates/pinch64-core)|native-rsp (*)
slint v1.19.1|accessibility,backend-winit,renderer-femtovg-wgpu,renderer-software
i-slint-backend-winit v1.19.1|wayland,x11
dpi v0.1.2|default,std
sdl3 v0.23.0|build-from-source-static,default
sdl3-sys v0.7.4+SDL-3.4.22|link-static
rfd v0.18.0|xdg-portal
"""
COMMIT = "0123456789abcdef" * 2 + "01234567"
RENDERER = "c" * 40
EPOCH = 1700000000
WINDOWS = patch.multiple(
    player, WINDOWS=True, PLAYER="pinch64.exe", TARGET="x86_64-pc-windows-msvc"
)


class TemporaryFiles(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()

    def write(self, name, data=b"data"):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return path


class Recipe(TemporaryFiles):
    def test_target_features_keep_the_production_backends_and_engines(self):
        features = player.player_features(TREE)
        self.assertEqual(features["pinch64-slint"], ["player"])
        self.assertEqual(features["pinch64-host"], ["archive-content", "native-rsp", "rdp"])
        self.assertEqual(features["pinch64-core"], ["native-rsp"])
        for invalid in [
            TREE.replace("native-rsp", "default"),
            TREE.replace("renderer-software", "renderer-skia"),
            TREE.replace("link-static", "default"),
            TREE + "slint v1.19.1|live-preview\n",
            TREE + "i-slint-backend-qt v1.19.1|\n",
            TREE + "i-slint-backend-testing v1.19.1|\n",
        ]:
            with self.subTest(tree=invalid), self.assertRaises(player.Failure):
                player.player_features(invalid)

    def test_clean_build_keeps_job_limits_and_excludes_local_overrides(self):
        flags = {
            "SLINT_LIVE_PREVIEW": "1", "SLINT_STYLE": "something",
            "SLINT_FONT_PATH": "private", "SLINT_DEFAULT_FONT": "private",
            "SDL3_LIB_DIR": "private", "CMAKE_TOOLCHAIN_FILE": "other",
            "CARGO_BUILD_TARGET": "other", "RUSTC_WRAPPER": "private",
            "CARGO_PROFILE_RELEASE_DEBUG": "1", "RUSTFLAGS": "other",
            "CXXFLAGS": "other", "CC_x86_64-pc-windows-msvc": "other", "CL": "other",
        }
        env = player.build_environment(self.root, EPOCH, True, {
            **flags, "CARGO_HOME": "old-home", "CARGO_NET_OFFLINE": "false",
            "CARGO_TARGET_DIR": "old-target", "CARGO_BUILD_BUILD_DIR": "old-build",
            "CARGO_BUILD_JOBS": "3", "CMAKE_BUILD_PARALLEL_LEVEL": "2",
        })
        self.assertFalse(flags.keys() & env.keys())
        self.assertEqual(env["CARGO_BUILD_JOBS"], "3")
        self.assertEqual(env["CMAKE_BUILD_PARALLEL_LEVEL"], "2")
        self.assertEqual(env["SOURCE_DATE_EPOCH"], "1700000000")
        self.assertEqual(env["CARGO_NET_OFFLINE"], "true")
        self.assertEqual(Path(env["CARGO_HOME"]), self.root / "cargo-home")
        self.assertEqual(list(Path(env["CARGO_HOME"]).iterdir()), [])
        for key in ("CARGO_BUILD_BUILD_DIR", "CARGO_TARGET_DIR"):
            self.assertEqual(Path(env[key]), self.root / "target")
        source = self.root / "src"
        player.map_paths(env, source, source / "vendor", [source / "vendor/aws-lc-sys-1"])
        mapped = env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
        self.assertLess(mapped.index(f"--remap-path-prefix={source}=/pinch64"),
                        mapped.index(f"--remap-path-prefix={source / 'vendor'}=/vendor"))
        if not player.WINDOWS:
            for key in ("CFLAGS", "CXXFLAGS"):
                self.assertIn(f"-ffile-prefix-map={source / 'vendor'}=/vendor", env[key])

    @WINDOWS
    def test_msvc_trims_sdl_in_each_source_layout_and_links_reproducibly(self):
        source = self.root / "new build/src"
        for registry in (self.root / "home/registry/src/index", source / "vendor"):
            env = player.build_environment(self.root, EPOCH, False, {})
            sdl, aws_lc = registry / "sdl3-src-3.4.22", registry / "aws-lc-sys-0.48.0"
            # Its build script names its sources by an 8.3 path, in which the
            # crate's own name depends on its neighbors. A volume without
            # those names returns the path itself.
            for short in (self.root / "INDEX~1/AWS-LC~2.0", registry / "AWS-LC~2.0", aws_lc):
                with patch.object(player, "short_path", lambda p: short if p == aws_lc else p):
                    player.map_paths(env, source, registry, [sdl, aws_lc])
                # A quoted argument doubles the backslash before its quote.
                trims = [t.strip(' "').rstrip(os.sep) + os.sep
                         for t in env["CL"].split("/d1trimfile:")[1:]]
                for crate in (sdl, aws_lc, short):
                    file = str(crate / "src/file.c")
                    # One match, so that MSVC has no choice.
                    self.assertEqual([t for t in trims if file.startswith(t)], [f"{crate}{os.sep}"])
            self.assertIn("-Clink-arg=/Brepro", env["CARGO_ENCODED_RUSTFLAGS"])
            self.assertIn("-Clink-arg=/DEBUG:NONE", env["CARGO_ENCODED_RUSTFLAGS"])
            self.assertEqual(env["CMAKE_GENERATOR"], "Ninja")

    def test_offline_rebuild_rejects_a_registry_dependency_outside_vendor(self):
        source = self.root / "src"
        packages = [
            {"name": name, "version": "1", "source": "registry+example",
             "manifest_path": str(source / directory / name / "Cargo.toml")}
            for name, directory in (("sdl3-src", "vendor"), ("slint", "outside"))
        ]
        with patch.object(player, "run", return_value=player.TARGET), \
                patch.object(player, "metadata", return_value=packages), \
                patch.object(subprocess, "run") as command:
            with self.assertRaisesRegex(player.Failure, "slint must come from"):
                player.build(source, self.root, COMMIT, RENDERER, EPOCH, offline=True)
            command.assert_not_called()

    @WINDOWS
    def test_literal_build_paths_fail_even_as_wide_or_mixed_case_strings(self):
        roots = [(PureWindowsPath("D:/new build"), "/pinch64")]
        for encoding in ("utf-8", "utf-16-le"):
            image = b"MZ\0" + r"d:\NEW build/src\renderer.cpp".encode(encoding)
            with self.assertRaisesRegex(player.Failure, "pinch64"):
                player.check_paths(image, roots)
        player.check_paths(b"D:/new build-extra/src/file.rs", roots)
        short = PureWindowsPath("D:/NEWBUI~1/src")
        with patch.object(player, "short_path", lambda path: short):
            with self.assertRaisesRegex(player.Failure, "local source path"):
                player.check_paths(b"d:\\newbui~1\\SRC\\file.c", roots)

    def test_images_that_differ_name_the_text_that_does(self):
        same = b"\0shared text\0"
        first, second = player.differing_text(
            same + b"AWS-LC~1.0/crypto/err.c\0short", same + b"AWS-LC~2.0/crypto/err.c\1"
        )
        self.assertEqual(first, [b"AWS-LC~1.0/crypto/err.c"])
        self.assertEqual(second, [b"AWS-LC~2.0/crypto/err.c"])
        noise = b"\0".join(b" %07d" % n for n in range(100))
        first, _ = player.differing_text(noise + b"\0crypto/err.c", b"")
        self.assertEqual((first[0], len(first)), (b"crypto/err.c", 20))

    @unittest.skipUnless(sys.platform == "win32", "8.3 names")
    def test_a_short_path_names_the_same_folder(self):
        folder = self.root / "a folder with a long name"
        folder.mkdir()
        self.assertTrue(player.short_path(folder).samefile(folder))
        missing = self.root / "missing"
        self.assertEqual(player.short_path(missing), missing)

    def test_crt_uses_x64_toolset_family_and_known_release_files_only(self):
        for version, family in (("14.40.1", 143), ("14.44.2", 143), ("14.52.3", 145)):
            self.write(f"{version}/x64/Microsoft.VC{family}.CRT/vcruntime140.dll")
        self.write("14.44.3/x86/Microsoft.VC143.CRT/vcruntime140.dll")
        env = {
            "VCToolsVersion": "14.44.35207\\",
            "VCToolsRedistDir": str(self.root / "14.52.3") + "\\",
        }
        crt = player.msvc_crt(env)
        self.assertEqual(crt, self.root / "14.44.2/x64/Microsoft.VC143.CRT")
        for name in ("msvcp140.dll", "VCRUNTIME140_1.DLL", "msvcp140_atomic_wait.dll",
                     "vcruntime140d.dll", "vccorlib140.dll", "other.dll"):
            self.write(crt / name, name.encode())
        written = {}
        components = player.install_crt(crt, written.__setitem__)
        self.assertEqual(set(written), {
            "vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "msvcp140_atomic_wait.dll"
        })
        self.assertEqual({c["name"] for c in components}, written.keys())
        for component in components:
            self.assertEqual(component["version"], "14.44.2")
            self.assertEqual(component["hashes"][0]["content"],
                             hashlib.sha256(written[component["name"]]).hexdigest())
        with self.assertRaisesRegex(player.Failure, "VC143"):
            player.msvc_crt({**env, "VCToolsVersion": "14.45.1"})
        with self.assertRaisesRegex(player.Failure, "developer shell"):
            player.msvc_crt({})


class Candidate(TemporaryFiles):
    def stage(self, name):
        work = self.root / name
        files = [
            player.PLAYER, "LICENSE", "COPYING.md", "PLAYER.md", "THIRD_PARTY.md", "SBOM.cdx.json",
            "licenses/example-1.0/LICENSE",
        ]
        if player.WINDOWS:
            files += ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll"]
        for file in files:
            self.write(work / "stage" / file, file.encode())
        (work / "stage" / player.PLAYER).chmod(0o755)
        self.write(work / "target/fixture.z64")
        return work

    def pack(self, work):
        with contextlib.redirect_stdout(io.StringIO()):
            return player.pack(work, {"commit": COMMIT, "source_date_epoch": EPOCH})

    def test_candidate_reproducible_and_every_extracted_byte_listed(self):
        builds = []
        for name in ("first", "elsewhere/second"):
            work = self.stage(name)
            output = self.pack(work)
            builds.append(output.read_bytes())
            folder = work / "unpacked"
            info = json.loads((folder / "MANIFEST.json").read_bytes())
            files = info["files"]
            extracted = {p.relative_to(folder).as_posix() for p in folder.rglob("*") if p.is_file()}
            self.assertEqual(extracted, files.keys() | {"MANIFEST.json"})
            self.assertNotIn("fixture.z64", str(extracted))
            for path, entry in files.items():
                data = (folder / path).read_bytes()
                self.assertEqual(entry["sha256"], hashlib.sha256(data).hexdigest())
                self.assertEqual(entry["size"], len(data))
            if not player.WINDOWS:
                self.assertEqual(output.name,
                                 "pinch64-player-0123456789ab-x86_64-unknown-linux-gnu.tar.gz")
                self.assertTrue(files["bin/pinch64"]["executable"])
                self.assertTrue(os.access(folder / "bin/pinch64", os.X_OK))
                with tarfile.open(output) as tar:
                    self.assertEqual(tar.getmember("bin/pinch64").mode, 0o755)
                    self.assertEqual(tar.getmember("bin/pinch64").mtime, EPOCH)
        self.assertEqual(builds[0], builds[1])

    @WINDOWS
    def test_windows_zip_has_top_level_runtime_and_no_development_files(self):
        output = self.pack(self.stage("win"))
        self.assertEqual(output.name, "pinch64-player-0123456789ab-x86_64-pc-windows-msvc.zip")
        with zipfile.ZipFile(output) as archive:
            for name in ("pinch64.exe", "vcruntime140.dll", "msvcp140.dll", "vcruntime140_1.dll"):
                self.assertIn(name, archive.namelist())
            self.assertNotIn("fixture.z64", archive.namelist())
            self.assertIsNone(archive.testzip())

    @WINDOWS
    def test_missing_or_surprising_runtime_fails(self):
        work = self.stage("win")
        stage = work / "stage"
        player.check_runtime(stage, ["KERNEL32.dll", "MSVCP140.dll"])
        for imports in ([], ["MSVCP140_1.DLL"], ["Qt6Core.dll"], ["SDL3.dll"]):
            with self.subTest(imports=imports), self.assertRaises(player.Failure):
                player.check_runtime(stage, imports)
        (stage / "vcruntime140_1.dll").unlink()
        with self.assertRaisesRegex(player.Failure, "vcruntime140_1"):
            self.pack(work)
        self.assertFalse((work / "unpacked").exists())

    def test_no_extra_payload_or_missing_metadata(self):
        for other in ("other.dll", "lib/libQt6Core.so", "profile/save.sav"):
            with self.subTest(other=other):
                work = self.stage(other)
                self.write(work / "stage" / other)
                with self.assertRaisesRegex(player.Failure, "unexpected package file"):
                    self.pack(work)
        work = self.stage("empty")
        self.write(work / "stage/THIRD_PARTY.md", b"")
        with self.assertRaisesRegex(player.Failure, "THIRD_PARTY"):
            self.pack(work)

    @unittest.skipIf(player.WINDOWS, "Linux file modes and symlinks")
    def test_non_executable_and_links_are_rejected(self):
        work = self.stage("bad")
        stage = work / "stage"
        (stage / "bin/pinch64").chmod(0o644)
        with self.assertRaisesRegex(player.Failure, "not executable"):
            player.check_runtime(stage, ["libc.so.6"])
        (stage / "licenses/link").symlink_to("../LICENSE")
        with self.assertRaisesRegex(player.Failure, "unexpected file type"):
            self.pack(work)

    def test_corrupt_extraction_never_gets_candidate_name(self):
        work = self.stage("bad")
        run = subprocess.run

        def damage(*args, **kwargs):
            run(*args, **kwargs)
            self.write(work / "unpacked" / player.PLAYER, b"different")

        with patch.object(subprocess, "run", damage):
            with self.assertRaisesRegex(player.Failure, "archive mismatch"):
                self.pack(work)
        self.assertEqual(list(work.glob("pinch64-player-*")), [])

    def test_nested_scan_failure_prevents_publication(self):
        work = self.stage("unreadable")
        iterdir = Path.iterdir

        def inaccessible(path):
            if path == work / "stage/licenses/example-1.0":
                raise PermissionError("cannot scan licenses")
            return iterdir(path)

        with patch.object(Path, "iterdir", inaccessible):
            with self.assertRaisesRegex(PermissionError, "cannot scan licenses"):
                self.pack(work)
        self.assertFalse((work / "unpacked").exists())


class Rebuild(TemporaryFiles):
    @patch("builtins.print")
    def test_generated_ui_and_service_inventory_cannot_disappear(self, _print):
        env = {"CARGO_TARGET_DIR": str(self.root)}
        ui = "surface_tests::desktop_controls_on_the_semantic_backend"
        cases = list(player.TESTS)
        self.assertIn(ui, cases)
        self.assertIn("app::room::tests::closing_a_room_waits_for_a_save_or_confirmation", cases)
        self.assertTrue(any(case.startswith("progress::tests::") for case in cases))

        def result(cases):
            return subprocess.CompletedProcess(
                [], 0, "".join(f"test {case} ... ok\n" for case in cases)
            )

        with patch.object(player.subprocess, "run", return_value=result(cases)) as run:
            player.test_candidate(self.root, env)
            self.assertIn("pinch64-slint", run.call_args.args[0])
            self.assertIn("pinch64-player", run.call_args.args[0])
            self.assertEqual(run.call_args.kwargs["env"]["SLINT_EMIT_DEBUG_INFO"], "1")
            self.assertNotIn("SLINT_EMIT_DEBUG_INFO", env)
        wrong_results = [[], [ui]]
        for case in cases:
            wrong_results.extend(([c for c in cases if c != case], cases + [case]))
        for wrong in wrong_results:
            with patch.object(player.subprocess, "run", return_value=result(wrong)):
                with self.assertRaisesRegex(player.Failure, "passing result"):
                    player.test_candidate(self.root, env)

    def test_required_cases_exist_in_the_sources(self):
        # A renamed test otherwise fails only at the end of the Windows build.
        crates = Path(__file__).resolve().parents[2] / "crates"
        sources = "".join(
            path.read_text(encoding="utf-8")
            for crate in ("pinch64-player", "pinch64-slint")
            for path in sorted((crates / crate / "src").rglob("*.rs"))
        )
        for case in player.TESTS:
            with self.subTest(case=case):
                name = case.rpartition("::")[2]
                self.assertRegex(sources, rf"#\[test\]\n *fn {name}\(")

    def test_source_rebuild_uses_unpacked_sources_and_the_pinned_renderer(self):
        repo = self.root / "repo"
        self.write(repo / libretro.SUBMODULE / ".git")
        self.write(repo / "private.z64")
        self.write(repo / "source", b"local edits")
        work = self.root / "out"

        def git_tar(where, sha):
            archive = io.BytesIO()
            with tarfile.open(fileobj=archive, mode="w") as tar:
                if where == repo:
                    self.assertEqual(sha, COMMIT)
                    name, data = "source", b"committed"
                else:
                    self.assertEqual((where, sha), (repo / libretro.SUBMODULE, RENDERER))
                    name, data = "renderer", b"pinned"
                entry = tarfile.TarInfo(name)
                entry.size = len(data)
                tar.addfile(entry, io.BytesIO(data))
            return archive.getvalue()

        def write_source(repo, source, env, commit, renderer, epoch, where, dest):
            archive = dest / f"pinch64-{commit[:12]}-source.tar.gz"
            entries = libretro.source_entries(repo, commit, renderer, where / "vendor")
            for name in ("Cargo.lock", "Cargo.toml", "vendor/test-1/Cargo.toml",
                         "crates/pinch64-slint/Cargo.toml", "crates/pinch64-libretro/Cargo.toml",
                         "crates/pinch64-player/Cargo.toml"):
                entries[name] = (0o644, b"contents")
            digest = libretro.source_archive(entries, f"pinch64-{commit[:12]}", archive, epoch)
            return archive, digest, "index"

        def build(source, where, commit, renderer, epoch, offline, pgo):
            self.assertTrue(pgo)
            self.assertEqual((commit, renderer, epoch), (COMMIT, RENDERER, EPOCH))
            self.assertEqual((source / "source").read_bytes(), b"committed")
            self.assertEqual((source / libretro.SUBMODULE / "renderer").read_bytes(), b"pinned")
            self.assertFalse((source / "private.z64").exists())
            self.assertEqual(offline, where == work / "verify")
            self.assertEqual((source / ".cargo/config.toml").is_file(), offline)
            return self.write(where / "package", b"same"), {}

        with patch.object(player, "run", side_effect=[COMMIT, RENDERER, str(EPOCH)]), \
                patch.object(libretro, "git_tar", git_tar), \
                patch.object(libretro, "write_source", write_source), \
                patch.object(player, "build", side_effect=build) as built, \
                contextlib.redirect_stdout(io.StringIO()):
            player.candidate(repo, "HEAD", work, True, True, pgo=True)
        self.assertEqual(built.call_count, 2)
        archive = work / "pinch64-0123456789ab-source.tar.gz"
        self.assertTrue(archive.is_file())
        inputs = libretro.source_digest(archive, COMMIT, RENDERER)
        self.assertEqual((work / "package.source-sha256").read_text(),
                         f"{player.sha256(work / 'package')} {inputs}\n")

    def test_different_second_archive_fails_verification(self):
        repo = self.root / "repo"
        self.write(repo / libretro.SUBMODULE / ".git")

        def build(source, work, commit, renderer, epoch, offline, pgo):
            self.assertFalse(offline or pgo)
            self.write(work / "unpacked/README", b"same")
            self.write(work / "unpacked" / player.PLAYER, b"same")
            return self.write(work / "package", work.name.encode()), {}

        with patch.object(player, "run", side_effect=[COMMIT, RENDERER, str(EPOCH)]), \
                patch.object(player, "export") as export, patch.object(player, "build", build):
            with self.assertRaisesRegex(player.Failure, "second archive differs"):
                player.candidate(repo, "HEAD", self.root / "out", False, True)
            self.assertEqual(export.call_count, 2)


    def test_metadata_mismatch_names_fields_without_accepting_or_leaking_values(self):
        repo = self.root / "repo"
        self.write(repo / libretro.SUBMODULE / ".git")
        work = self.root / "out"

        def build(source, where, commit, renderer, epoch, offline, pgo):
            second = where.name == "verify"
            self.write(where / "unpacked" / player.PLAYER, b"same")
            self.write(where / "unpacked/MANIFEST.json", json.dumps({
                "profile_guided": {"profile_text_sha256": "private-value-b" if second else "private-value-a"},
                "files": {"SBOM.cdx.json": {"sha256": "another-value-b" if second else "another-value-a"}},
            }).encode())
            self.write(where / "unpacked/SBOM.cdx.json", json.dumps({
                "components": [{"version": 2 if second else 1}],
            }).encode())
            return self.write(where / "package", where.name.encode()), {}

        output = io.StringIO()
        with patch.object(player, "run", side_effect=[COMMIT, RENDERER, str(EPOCH)]), \
                patch.object(player, "export"), patch.object(player, "build", build), \
                contextlib.redirect_stdout(output):
            with self.assertRaisesRegex(player.Failure, "archive mismatch: MANIFEST.json"):
                player.candidate(repo, "HEAD", work, False, True, pgo=True)
        recorded = output.getvalue()
        self.assertIn('MANIFEST.json: differing field "/profile_guided/profile_text_sha256"', recorded)
        self.assertIn('MANIFEST.json: differing field "/files/SBOM.cdx.json/sha256"', recorded)
        self.assertIn('SBOM.cdx.json: differing field "/components/0/version"', recorded)
        self.assertNotIn("private-value", recorded)
        self.assertNotIn("another-value", recorded)
        self.assertNotIn("verified:", recorded)

    def test_metadata_diagnostic_is_bounded_and_does_not_hide_invalid_or_equal_json(self):
        first, second = self.root / "first", self.root / "second"
        for name, a, b in (
            ("MANIFEST.json", b'{"a": 1}', b'{"a":1}'),
            ("SBOM.cdx.json", b'{"a": 1}', b'invalid'),
        ):
            self.write(first / name, a)
            self.write(second / name, b)
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            player.report_metadata_differences(first, second, player.inventory(first), player.inventory(second))
        self.assertIn("MANIFEST.json: parsed values match; bytes or file metadata differ", output.getvalue())
        self.assertIn("SBOM.cdx.json: could not compare structured metadata", output.getvalue())
        self.assertEqual(list(player.differing_json_fields({"a/b~": None}, {"a/b~": False})), ["/a~1b~0"])
        self.write(first / "MANIFEST.json", json.dumps(dict.fromkeys(map(str, range(25)), 1)).encode())
        self.write(second / "MANIFEST.json", json.dumps(dict.fromkeys(map(str, range(25)), 2)).encode())
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            player.report_metadata_differences(first, second, player.inventory(first), player.inventory(second))
        self.assertEqual(output.getvalue().count("MANIFEST.json: differing field"), 20)
        self.assertIn("MANIFEST.json: additional differing fields omitted", output.getvalue())


class ProfileGuided(TemporaryFiles):
    """Training builds one feature graph and runs only public images."""

    def setUp(self):
        super().setUp()
        self.source = self.root / "src"
        self.sysroot = self.root / "toolchain"
        name = "llvm-profdata.exe" if player.WINDOWS else "llvm-profdata"
        self.write(Path("src") / player.TRAINING_SCENE, b"scene")
        self.profdata = self.write(f"toolchain/lib/rustlib/{player.TARGET}/bin/{name}")
        self.env = {"CARGO_ENCODED_RUSTFLAGS": "--remap-path-prefix=/a=/b", "PATH": "x",
                    "PINCH64_NATIVE_RSP": "0", "llvm_profile_file": "elsewhere"}
        self.commands = []
        self.directories = {}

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
        trainer = Path(env["CARGO_TARGET_DIR"]) / "release/build/pinch64-headless/0a/out"
        self.write(trainer / Path(player.PLAYER).name)
        self.commands.append((cmd, env))

    def test_trainer_shares_the_player_graph_and_profile_is_ordered_and_filtered(self):
        with patch.object(player, "run", side_effect=self.fake_run()), \
                patch.object(subprocess, "run", side_effect=self.built):
            merged, info = player.train(self.source, self.root, self.env, offline=True)
        build, build_env = next((c, e) for c, e in self.commands if c[:2] == ["cargo", "build"])
        self.assertEqual(build, player.BUILD + player.TRAINER_ARGS + ["--offline"])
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
                         [str(n) for n in (45, 45, 45, 45, player.SCENE_FIELDS, player.SCENE_FIELDS)])
        for cmd, _ in runs:
            self.assertEqual(self.directories[tuple(cmd)], self.root / "pgo-images")
        for cmd, env in runs:
            self.assertIn("pinch64-headless", cmd[0])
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
        text = self.root / "player.proftext"
        self.assertEqual(index[1:], ["merge", "-o", str(merged), str(text)])
        self.assertEqual(merged, self.root / "player.profdata")
        self.assertEqual(info["inputs"], ["a.z64", "b.z64", "training.z64"])
        self.assertEqual(info["profile_text_sha256"], hashlib.sha256(b"merged\n").hexdigest())
        self.assertEqual(info["llvm_profdata"], "LLVM version 23.1.5-rust")
        # The source-archive rebuild is offline; its manifest must still match.
        with tempfile.TemporaryDirectory() as other, \
                patch.object(player, "run", side_effect=self.fake_run()), \
                patch.object(subprocess, "run", side_effect=self.built):
            self.assertEqual(player.train(self.source, Path(other), self.env, offline=False)[1],
                             info)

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
        path = self.root / "player.proftext"
        for site in (first, second):
            for newline in (b"\n", b"\r\n"):
                path.write_bytes((profile % site).replace(b"\n", newline))
                player.drop_generated_targets(path)
                self.assertEqual(path.read_bytes(), expected.replace(b"\n", newline))
        for broken in (b"4" + second[1:], b"** External Symbol **:3\n"):
            path.write_bytes(profile % broken)
            with self.assertRaises(player.Failure):
                player.drop_generated_targets(path)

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
        path = self.root / "player.proftext"
        for newline in (b"\n", b"\r\n"):
            mixed = [f for pair in zip(unreached, entered) for f in pair] + unreached[1:]
            path.write_bytes((header + b"".join(mixed)).replace(b"\n", newline))
            player.drop_unreached(path)
            self.assertEqual(path.read_bytes(),
                             (header + b"".join(entered)).replace(b"\n", newline))

    def test_training_refuses_a_graph_that_changes_player_features(self):
        changed = TREE.replace("native-rsp (*)", "native-rsp,rdp-output-window") + \
            "pinch64-headless v0.1.0 (/src/crates/pinch64-headless)|rdp\n"
        with patch.object(player, "run", side_effect=self.fake_run(combined=changed)), \
                patch.object(subprocess, "run") as command:
            with self.assertRaisesRegex(player.Failure, "changes player crate features: pinch64-core"):
                player.train(self.source, self.root, self.env, offline=False)
            command.assert_not_called()
        # Two copies of one crate whose features merely move between them.
        twice = "dpi v0.1.2|default\ndpi v0.1.2|std\n"
        moved = "dpi v0.1.2|default,std\ndpi v0.1.2|std\n"
        with patch.object(player, "run", side_effect=lambda cmd, *a, **k: (
                moved if "pinch64-headless" in cmd else twice)):
            with self.assertRaisesRegex(player.Failure, "dpi"):
                player.check_trainer_graph(self.source, self.env)

    def test_a_plain_build_still_refuses_a_graph_that_training_changes(self):
        # Pull requests skip training, so this is their only check of it.
        package = ("1.19.1", self.root / "registry/slint")
        with patch.object(player, "run", return_value=player.TARGET), \
                patch.object(player, "metadata", return_value=[]), \
                patch.object(player, "package", return_value=package), \
                patch.object(player, "map_paths", return_value=[]), \
                patch.object(player, "player_features", return_value={}), \
                patch.object(player, "crates", return_value=[]), \
                patch.object(player, "check_trainer_graph", side_effect=player.Failure("graph")), \
                patch.object(subprocess, "run") as command:
            with self.assertRaisesRegex(player.Failure, "graph"):
                player.build(self.source, self.root, COMMIT, RENDERER, EPOCH, offline=False)
            command.assert_not_called()

    def test_missing_tools_trainer_images_or_profiles_fail(self):
        cases = {
            "no generated training images": dict(images=()),
            "training wrote no fast profile": dict(profiles=False),
            "did not run on the fast engine": dict(fast=False),
        }
        for message, options in cases.items():
            with self.subTest(message), tempfile.TemporaryDirectory() as work, \
                    patch.object(player, "run", side_effect=self.fake_run(**options)), \
                    patch.object(subprocess, "run", side_effect=self.built):
                with self.assertRaisesRegex(player.Failure, message):
                    player.train(self.source, Path(work), self.env, offline=False)
        with patch.object(player, "run", side_effect=self.fake_run()), \
                patch.object(subprocess, "run"):
            with self.assertRaisesRegex(player.Failure, "expected one headless trainer"):
                player.train(self.source, self.root, self.env, offline=False)
        self.profdata.unlink()
        with patch.object(player, "run", side_effect=self.fake_run()), \
                patch.object(subprocess, "run") as command:
            with self.assertRaisesRegex(player.Failure, "llvm-tools-preview"):
                player.train(self.source, self.root / "other", self.env, offline=False)
            command.assert_not_called()


class Notices(TemporaryFiles):
    def setUp(self):
        super().setUp()
        self.packages, self.linked, self.checksums = [], [], {}
        self.info = {
            "commit": COMMIT, "parallel_rdp_export": RENDERER, "source_date_epoch": EPOCH,
            "features": {"dpi": ["std"]}, "player": "pinch64.exe", "slint": "1.19.1",
        }
        self.crate("slint-build", "1.19.1")
        self.crate("i-slint-compiler", "1.19.1", files=["LICENSES/Apache-2.0.txt"])
        self.crate("slint", "1.19.1", "GPL-3.0-only OR LicenseRef-Slint-Software-3.0",
                   ["LICENSES/GPL-3.0-only.txt", "LICENSES/LicenseRef-Slint-Software-3.0.md"])
        self.crate("dpi", "0.1.2", "Apache-2.0 AND MIT", ["LICENSE", "LICENSE-LIBM-MIT"])
        self.crate("option-ext", "0.2.0", "MPL-2.0", ["LICENSE.txt"])
        self.crate("sdl3-src", "3.4.22", files=[
            "SDL/LICENSE.txt", "SDL/src/video/yuv2rgb/LICENSE", "SDL/src/hidapi/AUTHORS.txt",
            "SDL/src/hidapi/LICENSE.txt", "SDL/src/hidapi/LICENSE-gpl3.txt",
        ])
        self.crate("accesskit", "0.25.2", "MIT OR Apache-2.0")
        self.crate("taffy", "0.15.1", "MIT")
        self.write("sysroot/share/doc/rust/COPYRIGHT-library.html")

    def crate(self, name, version, license_=None, files=()):
        directory = self.root / f"{name}-{version}"
        manifest = self.write(directory / "Cargo.toml")
        for file in files:
            self.write(directory / file, file.encode())
        self.packages.append({"name": name, "version": version, "manifest_path": str(manifest)})
        self.checksums[name, version] = hashlib.sha256(name.encode()).hexdigest()
        if license_:
            self.linked.append(((name, version), (license_, directory, False)))

    def local_patch(self, key):
        name, version = key
        directory = player.REPO / package_inputs.PATCHED_SOURCES[key]
        pkg = {"name": name, "version": version, "source": None,
               "manifest_path": str(directory / "Cargo.toml")}
        self.packages.append(pkg)
        self.linked.extend(package_inputs.parse_tree(f"{name} v{version}|MIT", [pkg]))
        return directory

    def check_patch_notice(self, files, sbom, key, source):
        name, version = key
        relative = package_inputs.PATCHED_SOURCES[key]
        self.assertEqual(files[f"licenses/{name}-{version}/LICENSE"], (source / "LICENSE").read_bytes())
        self.assertIn(f"{relative}/PINCH64.md".encode(), files["THIRD_PARTY.md"])
        patched, = (item for item in sbom["components"] if item["name"] == name)
        self.assertNotIn("purl", patched)
        self.assertEqual(patched["licenses"], [{"expression": "MIT"}])
        self.assertEqual(patched["bom-ref"], f"patched:{name}@{version}")
        self.assertIn(patched["bom-ref"], sbom["dependencies"][0]["dependsOn"])
        self.assertIn(f"/{COMMIT}/{relative}", patched["externalReferences"][0]["url"])
        self.assertEqual(patched["hashes"], [{
            "alg": "SHA-256", "content": package_inputs.source_tree_sha256(source),
        }])

    def collect(self, windows=True):
        def rust_tool(command, cwd, env):
            if command[-1] == "sysroot":
                return str(self.root / "sysroot")
            return "rustc 1.100.1"

        files = {}

        def put(name, data):
            self.assertNotIn(name, files)
            self.assertTrue(data, name)
            files[name] = data

        native = [{
            "name": "Vulkan-Headers", "version": "1.4.350", "bom-ref": "native:vulkan-headers",
            "type": "library", "licenses": [{"expression": "Apache-2.0"}],
        }]
        crt = [{"type": "library", "bom-ref": "microsoft:msvcp140.dll", "name": "msvcp140.dll"}]
        with patch.object(package_inputs, "run", rust_tool), \
                patch.object(package_inputs, "native_components", return_value=native.copy()), \
                patch.object(player_notices, "native_components", return_value=native.copy()), \
                patch.object(player_notices, "lock_checksums", return_value=self.checksums):
            player_notices.notices(
                player.REPO, {}, self.info, self.packages, self.linked, crt if windows else [],
                "a" * 64, put,
            )
        return files

    def test_program_grant_and_selected_licenses_are_distinct(self):
        self.crate("clipboard-win", "5.5.0", "BSL-1.0")
        rfd = self.local_patch(package_inputs.RFD)
        files = self.collect()
        self.assertIn(b"GPL-3.0-or-later", files["COPYING.md"])
        self.assertIn(b"Artwork rights are reserved", files["COPYING.md"])
        self.assertIn(b"desktop artwork rights are reserved", files["THIRD_PARTY.md"])
        self.assertIn(b"vendor/option-ext-0.2.0/", files["THIRD_PARTY.md"])
        self.assertIn(b"Android Open Source Project", files["THIRD_PARTY.md"])
        self.assertIn(b"Microsoft Corporation", files["licenses/native/Fluent-MIT.txt"])
        self.assertIn(b"Flutter Authors", files["licenses/native/Flutter-BSD-3-Clause.txt"])
        self.assertIn(b"Visly Inc.", files["licenses/taffy-0.15.1/taffy-MIT.txt"])
        clipboard = files["licenses/clipboard-win-5.5.0/clipboard-win-BSL-1.0.txt"]
        self.assertIn(b"Boost Software License", clipboard)
        self.assertEqual(files["licenses/slint-1.19.1/GPL-3.0-only.txt"], b"LICENSES/GPL-3.0-only.txt")
        self.assertNotIn("LicenseRef-Slint", str(files.keys()))
        self.assertEqual(files["licenses/SDL/src/hidapi/LICENSE-gpl3.txt"],
                         b"SDL/src/hidapi/LICENSE-gpl3.txt")
        self.assertIn("licenses/SDL/src/video/yuv2rgb/LICENSE", files)
        self.assertNotIn("licenses/native/Cantarell-OFL-1.1.txt", files)
        self.assertNotIn("licenses/native/portal-window-MIT.txt", files)
        self.assertEqual(self.info["missing_license_texts"], [])
        sbom = json.loads(files["SBOM.cdx.json"])
        subject = sbom["metadata"]["component"]
        self.assertEqual(subject["licenses"], [{"expression": "GPL-3.0-only"}])
        self.assertEqual((subject["type"], subject["bom-ref"]), ("application", "pinch64.exe"))
        components = {item["name"]: item for item in sbom["components"]}
        for name, selected in (
            ("slint", "GPL-3.0-only"), ("accesskit", "Apache-2.0"), ("dpi", "Apache-2.0"),
            ("option-ext", "MPL-2.0"), ("SDL", "Zlib AND BSD-3-Clause AND GPL-3.0-only"),
            ("Flutter scroll simulations and velocity trackers", "BSD-3-Clause"),
            ("Android OverScroller spline", "Apache-2.0"),
        ):
            self.assertEqual(components[name]["licenses"], [{"expression": selected}])
        self.assertEqual(components["SDL"]["hashes"][0]["content"], self.checksums["sdl3-src", "3.4.22"])
        self.assertIn("msvcp140.dll", components)
        self.check_patch_notice(files, sbom, package_inputs.RFD, rfd)

    def test_linux_font_portal_and_local_patch_have_their_own_notices(self):
        self.info["player"] = "bin/pinch64"
        rfd = self.local_patch(package_inputs.RFD)
        font = "src/title/Cantarell-Regular.ttf"
        self.crate("sctk-adwaita", "0.10.1", files=[font])
        self.crate("wayland-protocols", "0.32.13", files=["protocols/COPYING"])
        self.crate("wayland-protocols-plasma", "0.3.12", files=["plasma-wayland-protocols/COPYING.LIB"])
        with self.assertRaisesRegex(player.Failure, "Cantarell"):
            self.collect(windows=False)
        digest = hashlib.sha256(font.encode()).hexdigest()
        with patch.object(player_notices, "CANTARELL_SHA256", digest):
            files = self.collect(windows=False)
        self.assertIn(b"Jakub Steiner", files["licenses/native/Cantarell-OFL-1.1.txt"])
        self.assertIn(b"SIL OPEN FONT LICENSE", files["licenses/native/Cantarell-OFL-1.1.txt"])
        self.assertEqual(files["licenses/native/portal-window-MIT.txt"],
                         (rfd / "src/backend/xdg_desktop_portal/window_identifier/LICENSE").read_bytes())
        self.assertIn("licenses/native/plasma-COPYING.LIB", files)
        sbom = json.loads(files["SBOM.cdx.json"])
        font, = (item for item in sbom["components"] if item["name"] == "Cantarell Regular")
        self.assertEqual(font["hashes"][0]["content"], digest)
        self.check_patch_notice(files, sbom, package_inputs.RFD, rfd)

    def test_a_patched_crate_from_the_registry_still_requires_an_archive_checksum(self):
        self.crate("rfd", "0.18.0", "MIT", ["LICENSE"])
        self.checksums.pop(("rfd", "0.18.0"))
        with self.assertRaisesRegex(player.Failure, "Cargo.lock checksum for rfd"):
            self.collect()

    def test_changed_licenses_and_incomplete_inputs_cannot_ship(self):
        self.crate("unreviewed", "1", "MIT")
        with self.assertRaisesRegex(player.Failure, "missing license texts for unreviewed"):
            self.collect()
        self.checksums.pop(("unreviewed", "1"))
        with self.assertRaisesRegex(player.Failure, "Cargo.lock checksum"):
            self.collect()
        for key, license_ in (
            (("slint", "1.19.1"), "LicenseRef-Slint-Software-3.0"),
            (("taffy", "0.16.0"), "MIT"),
            (("accesskit", "0.25.2"), "MIT"),
        ):
            with self.subTest(key=key), self.assertRaises(player.Failure):
                player_notices.select_licenses([(key, (license_, self.root, False))], self.root, None, {})


if __name__ == "__main__":
    unittest.main()
