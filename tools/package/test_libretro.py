# SPDX-License-Identifier: GPL-3.0-or-later
"""Checks of the package script's parsing and archive steps (no build)."""

import gzip
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

from unittest.mock import patch

import libretro
import package_inputs


class ParseTree(unittest.TestCase):
    PACKAGES = (
        {
            "name": "pinch64-libretro",
            "version": "0.1.0",
            "manifest_path": "/src/crates/pinch64-libretro/Cargo.toml",
            "source": None,
        },
        {
            "name": "log",
            "version": "0.4.29",
            "manifest_path": "/cargo/registry/src/log-0.4.29/Cargo.toml",
            "source": "registry+https://github.com/rust-lang/crates.io-index",
        },
    )

    def test_dedupes_marks_local_and_strips_repeat_marker(self):
        tree = (
            "pinch64-libretro v0.1.0 (/src/crates/pinch64-libretro)|GPL-3.0-or-later\n"
            "log v0.4.29|MIT OR Apache-2.0\n"
            "log v0.4.29|MIT OR Apache-2.0 (*)\n"
            "\n"
        )
        self.assertEqual(
            package_inputs.parse_tree(tree, self.PACKAGES),
            [
                (
                    ("log", "0.4.29"),
                    (
                        "MIT OR Apache-2.0",
                        Path("/cargo/registry/src/log-0.4.29"),
                        False,
                    ),
                ),
                (
                    ("pinch64-libretro", "0.1.0"),
                    ("GPL-3.0-or-later", Path("/src/crates/pinch64-libretro"), True),
                ),
            ],
        )

    def test_only_reviewed_path_dependencies_survive_a_source_move(self):
        def metadata(source, *packages):
            data = {"workspace_members": ["core"], "packages": packages}
            with patch.object(package_inputs, "run", return_value=json.dumps(data)):
                return package_inputs.metadata(source, {})

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for source in (root / "checkout", root / "rebuilt" / "src"):
                def local(name, path, id_="external"):
                    return {"name": name, "version": "0.1.0", "id": id_, "source": None,
                            "manifest_path": str(source / path / "Cargo.toml")}

                core = local("pinch64-core", "crates/pinch64-core", "core")
                hybrid = local("pinch64-hybrid", "research/pinch64-hybrid")
                machine = local("pinch64-hybrid-machine", "research/pinch64-hybrid/machine")
                rfd = dict(local("rfd", "third_party/rfd-0.18.0"), version="0.18.0", license="MIT")
                packages = metadata(source, core, hybrid, machine, rfd)
                self.assertEqual(packages, [core, hybrid, machine, rfd])
                for invalid in (
                    dict(rfd, version="9.9.9"), dict(rfd, license="Apache-2.0"),
                    dict(rfd, manifest_path=str(root / "third_party/rfd/Cargo.toml")),
                ):
                    with self.subTest(package=invalid), self.assertRaises(libretro.Failure):
                        metadata(source, invalid)
                with self.assertRaisesRegex(libretro.Failure, "multiple sources"):
                    package_inputs.parse_tree(
                        "rfd v0.18.0|MIT", [rfd, dict(rfd, source="registry+example")],
                    )
                for invalid in (
                    local("unknown", "third_party/unknown"), dict(core, id="nonmember"),
                    local("pinch64-core", "vendor/pinch64-core", "core"),
                ):
                    with self.subTest(package=invalid), self.assertRaises(libretro.Failure):
                        metadata(source, invalid)


class SharedTexts(unittest.TestCase):
    def test_borrows_the_named_crates_texts(self):
        with tempfile.TemporaryDirectory() as temp:
            codegen = Path(temp, "cranelift-codegen")
            bitset = Path(temp, "cranelift-bitset")
            codegen.mkdir()
            bitset.mkdir()
            (codegen / "LICENSE").write_text("text")
            linked = [
                (("cranelift-bitset", "0.138.1"), ("x", bitset, False)),
                (("cranelift-codegen", "0.138.1"), ("x", codegen, False)),
            ]
            self.assertEqual(
                package_inputs.shared_texts("cranelift-bitset", linked), [codegen / "LICENSE"]
            )
            self.assertEqual(package_inputs.shared_texts("log", linked), [])


class ParseFloor(unittest.TestCase):
    def test_takes_the_newest_version_numerically(self):
        dynamic = (
            "Dynamic Section:\n"
            "  NEEDED               libstdc++.so.6\n"
            "  NEEDED               libc.so.6\n"
        )
        symbols = (
            "0 DF *UND* 0 GLIBC_2.9 memcpy\n"
            "0 DF *UND* 0 GLIBC_2.38 __isoc23_strtol\n"
            "0 DF *UND* 0 (GLIBCXX_3.4.30) _ZNSt\n"
            "0 DF *UND* 0 GLIBCXX_3.4.9 _ZNSo\n"
            "0 DF *UND* 0 CXXABI_1.3.9 _ZdlPvm\n"
        )
        self.assertEqual(
            libretro.parse_floor(dynamic, symbols),
            {
                "needed": ["libstdc++.so.6", "libc.so.6"],
                "GLIBC": "2.38",
                "GLIBCXX": "3.4.30",
                "CXXABI": "1.3.9",
            },
        )


class BuildEnv(unittest.TestCase):
    def test_drops_flags_and_profile_overrides(self):
        environ = {
            "PATH": "/bin",
            "CARGO_HOME": "/home/u/.cargo",
            "RUSTFLAGS": "-Ctarget-cpu=native",
            "CFLAGS_x86_64_unknown_linux_gnu": "-march=native",
            "TARGET_CXXFLAGS": "-O0",
            "CARGO_PROFILE_RELEASE_DEBUG": "true",
            "CARGO_INCREMENTAL": "1",
            "RUSTUP_TOOLCHAIN": "nightly",
            "RUSTC": "/other/rustc",
            "CFLAGS_x86_64-unknown-linux-gnu": "-march=native",
            "CARGO_TARGET_DIR": "/old",
            "CARGO_BUILD_BUILD_DIR": "/shared",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER": "clang",
        }
        env = libretro.build_env(Path("/s"), Path("/t"), 7, environ)
        for name in (
            "CFLAGS_x86_64_unknown_linux_gnu",
            "TARGET_CXXFLAGS",
            "CARGO_PROFILE_RELEASE_DEBUG",
            "CARGO_INCREMENTAL",
            "RUSTUP_TOOLCHAIN",
            "RUSTC",
            "CFLAGS_x86_64-unknown-linux-gnu",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER",
        ):
            self.assertNotIn(name, env)
        self.assertEqual(env["PATH"], "/bin")
        self.assertEqual(env["CARGO_TARGET_DIR"], str(Path("/t")))
        self.assertEqual(env["CARGO_BUILD_BUILD_DIR"], str(Path("/t")))
        self.assertEqual(env["SOURCE_DATE_EPOCH"], "7")
        self.assertEqual(env["LC_ALL"], "C")
        self.assertNotIn("native", env["RUSTFLAGS"])
        self.assertIn(f"--remap-path-prefix={Path('/s')}=/pinch64", env["RUSTFLAGS"])
        home = str(Path("/home/u/.cargo").resolve())
        self.assertIn(f"--remap-path-prefix={home}=/cargo", env["RUSTFLAGS"])
        self.assertEqual(env["CARGO_HOME"], home)

    @patch.object(libretro, "WINDOWS", True)
    def test_windows_build_uses_mapped_clang_and_reproducible_link(self):
        env = libretro.build_env(
            Path("source"), Path("target"), 7,
            {"CL": "/Zi", "LINK": "/DEBUG", "CC_X86_64_PC_WINDOWS_MSVC": "cl"},
        )
        for name in ("CL", "LINK", "CC_X86_64_PC_WINDOWS_MSVC"):
            self.assertNotIn(name, env)
        self.assertEqual(env["CC"], "clang-cl")
        self.assertEqual(env["CXX"], "clang-cl")
        self.assertIn("/clang:-ffile-prefix-map=source=/pinch64", env["CXXFLAGS"])
        self.assertIn("/EHsc", env["CXXFLAGS"])
        self.assertNotIn("/EHsc", env["CFLAGS"])
        self.assertIn("-Clinker=lld-link", env["RUSTFLAGS"])
        self.assertIn("-Clink-arg=/Brepro", env["RUSTFLAGS"])
        self.assertIn("-Clink-arg=/DEBUG:NONE", env["RUSTFLAGS"])
        self.assertIn("-Clink-arg=/MAP", env["RUSTFLAGS"])

    @patch.object(libretro, "WINDOWS", True)
    def test_windows_import_list_requires_recognized_output(self):
        output = "Dump of file core.dll\n    VCRUNTIME140.dll\n    KERNEL32.DLL\n"
        with patch.object(libretro, "run", return_value=output):
            self.assertEqual(
                libretro.runtime_floor(Path("core.dll")),
                {"needed": ["KERNEL32.DLL", "VCRUNTIME140.dll"]},
            )
        with patch.object(libretro, "run", return_value="File: core.dll"):
            with self.assertRaises(libretro.Failure):
                libretro.runtime_floor(Path("core.dll"))

    def test_vendored_crates_map_to_the_registry_path(self):
        env = libretro.build_env(
            Path("/s"), Path("/t"), 7, {"CARGO_HOME": "/c"}, "index.crates.io-0123"
        )
        registry = os.sep.join(["/cargo", "registry", "src", "index.crates.io-0123"])
        vendored = f"{Path('/s/vendor')}={registry}"
        # rustc and GCC apply the last matching prefix.
        rust = [f for f in env["RUSTFLAGS"].split() if f.startswith("--remap-path-prefix=")]
        self.assertEqual(rust[-1], f"--remap-path-prefix={vendored}")
        self.assertEqual(env["CFLAGS"].split()[-1].removeprefix("/clang:"), f"-ffile-prefix-map={vendored}")
        self.assertIn(f"--remap-path-prefix={Path('/s')}=/pinch64", rust)

    @patch.object(libretro, "WINDOWS", True)
    @patch.object(libretro.os, "sep", "\\")
    def test_windows_vendored_crates_keep_the_cargo_home_separators(self):
        env = libretro.build_env(
            Path("s"), Path("t"), 7, {"CARGO_HOME": "c"}, "index.crates.io-0123"
        )
        flags = env["RUSTFLAGS"].split() + env["CFLAGS"].split()
        self.assertIn(
            f"--remap-path-prefix={Path('s/vendor')}=/cargo\\registry\\src\\index.crates.io-0123",
            flags,
        )
        self.assertIn(
            f"/clang:-ffile-prefix-map={Path('s/vendor')}=/cargo\\registry\\src\\index.crates.io-0123",
            flags,
        )

    def test_refuses_whitespace_in_paths(self):
        with self.assertRaises(libretro.Failure):
            libretro.build_env(Path("/a b"), Path("/t"), 7, {"CARGO_HOME": "/c"})

    def test_a_trained_build_compiles_with_the_profile_it_records(self):
        record = {"profile_text_sha256": "a" * 64}

        def train(source, work, env, offline, build, package_args):
            self.assertEqual((offline, package_args), (True, libretro.PACKAGE_ARGS))
            return {**env, "RUSTFLAGS": env["RUSTFLAGS"] + " -Cprofile-use=/w/p"}, record

        with patch.object(libretro.training, "train", side_effect=train) as trained, patch.object(
            libretro.training, "check_trainer_graph"
        ) as checked, patch.object(
            libretro, "run", return_value=libretro.TARGET
        ), patch.object(libretro.subprocess, "run") as cargo:
            for pgo in (True, False):
                _, env, found = libretro.build(
                    Path("/s"), Path("/w"), 7, "c" * 40, {"CARGO_HOME": "/c"}, "index", pgo
                )
                used = cargo.call_args.kwargs["env"]
                self.assertEqual(used, env)
                self.assertEqual("-Cprofile-use=/w/p" in used["RUSTFLAGS"].split(), pgo)
                self.assertIn("--remap-path-prefix", used["RUSTFLAGS"])
                self.assertEqual(used["PINCH64_COMMIT"], "c" * 40)
                self.assertEqual(found, record if pgo else None)
            trained.assert_called_once()
            # An untrained build still refuses features that training would change.
            checked.assert_called_once()
            checked.side_effect = libretro.Failure("graph")
            cargo.reset_mock()
            with self.assertRaisesRegex(libretro.Failure, "graph"):
                libretro.build(Path("/s"), Path("/w"), 7, "c" * 40, {"CARGO_HOME": "/c"}, "index")
            cargo.assert_not_called()


class Archive(unittest.TestCase):
    def test_bytes_depend_only_on_contents(self):
        digests = []
        with tempfile.TemporaryDirectory() as tmp:
            for run, order in enumerate((("b", "a.so"), ("a.so", "b"))):
                stage = Path(tmp) / f"stage{run}"
                (stage / "licenses").mkdir(parents=True)
                for name in order:
                    (stage / name).write_bytes(name.encode() * 100)
                (stage / "licenses/x.txt").write_text("text")
                (stage / "a.so").chmod(0o600)
                for path in stage.rglob("*"):
                    os.utime(path, (run * 86400, run * 86400))
                out = Path(tmp) / f"out{run}.zip"
                digests.append(libretro.archive(stage, out, 1_700_000_000))
                self.assertEqual(
                    digests[-1], hashlib.sha256(out.read_bytes()).hexdigest()
                )
            with zipfile.ZipFile(out) as zf:
                self.assertEqual(zf.namelist(), ["a.so", "b", "licenses/x.txt"])
                self.assertEqual(zf.getinfo("a.so").external_attr >> 16, 0o100755)
                self.assertEqual(zf.getinfo("b").external_attr >> 16, 0o100644)
                self.assertEqual(zf.getinfo("b").date_time, (2023, 11, 14, 22, 13, 20))
        self.assertEqual(digests[0], digests[1])


class SourceArchive(unittest.TestCase):
    def test_bytes_depend_only_on_entries(self):
        entries = {
            "b/run.sh": (0o755, b"#!/bin/sh\n"),
            "a.txt": (0o644, b"text"),
        }
        digests = []
        with tempfile.TemporaryDirectory() as tmp:
            for run, order in enumerate((entries, dict(reversed(entries.items())))):
                out = Path(tmp) / f"out{run}.tar.gz"
                digests.append(libretro.source_archive(order, "root", out, 1_700_000_000))
                self.assertEqual(digests[-1], hashlib.sha256(out.read_bytes()).hexdigest())
            data = out.read_bytes()
        self.assertEqual(digests[0], digests[1])
        with gzip.GzipFile(fileobj=io.BytesIO(data)) as gz:
            gz.read()
            self.assertEqual(gz.mtime, 1_700_000_000)
        with tarfile.open(fileobj=io.BytesIO(data)) as tar:
            members = tar.getmembers()
            self.assertEqual([m.name for m in members], ["root/a.txt", "root/b/run.sh"])
            self.assertEqual([m.mode for m in members], [0o644, 0o755])
            self.assertTrue(all(m.mtime == 1_700_000_000 for m in members))
            self.assertTrue(all((m.uid, m.gid, m.uname, m.gname) == (0, 0, "", "") for m in members))
            self.assertEqual(tar.extractfile("root/a.txt").read(), b"text")

    @staticmethod
    def tar(files):
        raw = io.BytesIO()
        with tarfile.open(fileobj=raw, mode="w") as tar:
            for name, data in files.items():
                info = tarfile.TarInfo(name)
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
        return raw.getvalue()

    def entries(self, commit_files):
        trees = [self.tar(commit_files), self.tar({"LICENSE": b"mit"})]
        with tempfile.TemporaryDirectory() as vendor, patch.object(
            libretro, "git_tar", side_effect=trees
        ):
            (Path(vendor) / "log-0.4.29").mkdir()
            (Path(vendor) / "log-0.4.29/lib.rs").write_text("")
            return libretro.source_entries(Path("/repo"), "c" * 40, "d" * 40, Path(vendor))

    def test_combines_the_commit_export_and_vendored_crates(self):
        entries = self.entries({"Cargo.lock": b"lock"})
        self.assertEqual(
            sorted(entries),
            [
                ".cargo/config.toml",
                "Cargo.lock",
                "SOURCE.md",
                f"{libretro.SUBMODULE}/LICENSE",
                "vendor/log-0.4.29/lib.rs",
            ],
        )

    def test_offline_build_instructions_cover_both_binaries(self):
        source = self.entries({"Cargo.lock": b"lock"})["SOURCE.md"][1].decode()
        self.assertIn("third_party/rfd-0.18.0/", source)
        self.assertIn("cargo build --offline --locked --release -p pinch64-libretro", source)
        self.assertIn(
            "cargo build --frozen --release -p pinch64-slint --no-default-features "
            "--features player --bin pinch64", source,
        )
        self.assertIn("c" * 40, source)
        self.assertIn("d" * 40, source)

    def test_offline_configuration_keeps_the_checkout_command(self):
        alias = b'[alias]\nxtask = "run --locked --quiet -p pinch64-xtask --"\n'
        entries = self.entries({".cargo/config.toml": alias})
        config = entries[".cargo/config.toml"][1]
        self.assertTrue(config.startswith(alias))
        self.assertIn(b'[source.crates-io]', config)
        self.assertIn(b'directory = "vendor"', config)
        with self.assertRaises(libretro.Failure):
            self.entries({".cargo/config.toml": alias + b'[source.crates-io]\n'})

    def test_refuses_a_path_twice(self):
        for name in ("SOURCE.md", ".cargo/config.toml", "vendor/log-0.4.29/lib.rs"):
            with self.subTest(name), self.assertRaises(libretro.Failure):
                self.entries({name: b"x"})


class Sbom(unittest.TestCase):
    LINKED = [
        (("log", "0.4.29"), ("MIT/Apache-2.0", Path("/c/log"), False)),
        (("rustc_apfloat", "0.2.3+llvm-1"), ("Apache-2.0 WITH LLVM-exception", Path("/c/a"), False)),
        (("pinch64-core", "0.1.0"), ("GPL-3.0-or-later", Path("/s/core"), True)),
    ]
    NATIVES = [
        {"type": "library", "bom-ref": "native:a", "name": "a", "version": "1"},
        {"type": "library", "bom-ref": "native:b", "name": "b", "version": "1"},
    ]

    def bom(self, linked=LINKED):
        return json.loads(
            package_inputs.cyclonedx(
                "core", "c" * 40, "core.so", "f" * 64, linked,
                {("log", "0.4.29"): "a" * 64}, self.NATIVES, "rustc 1.100.1", 1_700_000_000,
            )
        )

    def test_reads_crates_io_checksums_from_the_lockfile(self):
        lock = (
            'version = 4\n\n[[package]]\nname = "log"\nversion = "0.4.29"\n'
            'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
            'checksum = "abc"\n\n[[package]]\nname = "pinch64-core"\nversion = "0.1.0"\n'
        )
        self.assertEqual(package_inputs.lock_checksums(lock), {("log", "0.4.29"): "abc"})

    def test_patch_hash_uses_relative_source_paths_and_contents(self):
        expected = hashlib.sha256(
            b"LICENSE\0" + hashlib.sha256(b"notice").digest()
            + b"src/lib.rs\0" + hashlib.sha256(b"patched").digest()
        ).hexdigest()
        with tempfile.TemporaryDirectory() as tmp:
            for root in (Path(tmp) / "checkout", Path(tmp) / "archive/src"):
                directory = root / "third_party/rfd-0.18.0"
                (directory / "src").mkdir(parents=True)
                code = directory / "src/lib.rs"
                code.write_bytes(b"patched")
                (directory / "LICENSE").write_bytes(b"notice")
                self.assertEqual(package_inputs.source_tree_sha256(directory), expected)
                code.write_bytes(b"upstream")
                self.assertNotEqual(package_inputs.source_tree_sha256(directory), expected)

    def test_lists_linked_crates_natives_and_std_but_not_workspace_crates(self):
        bom = self.bom()
        self.assertEqual(bom["specVersion"], "1.5")
        self.assertEqual(bom["metadata"]["timestamp"], "2023-11-14T22:13:20Z")
        self.assertEqual(bom["metadata"]["component"]["hashes"][0]["content"], "f" * 64)
        log, apfloat = bom["components"][:2]
        self.assertEqual(log["purl"], "pkg:cargo/log@0.4.29")
        self.assertEqual(log["licenses"], [{"expression": "MIT OR Apache-2.0"}])
        self.assertEqual(log["hashes"], [{"alg": "SHA-256", "content": "a" * 64}])
        self.assertEqual(apfloat["purl"], "pkg:cargo/rustc_apfloat@0.2.3%2Bllvm-1")
        self.assertNotIn("hashes", apfloat)
        names = [c["name"] for c in bom["components"]]
        self.assertEqual(names, ["log", "rustc_apfloat", "a", "b", "Rust standard library"])
        self.assertEqual(
            bom["dependencies"][0]["dependsOn"],
            [c["bom-ref"] for c in bom["components"]],
        )
        std = bom["components"][-1]
        self.assertEqual((std["version"], std["description"]), ("1.100.1", "rustc 1.100.1"))

    def test_refuses_a_crate_without_a_license_expression(self):
        with self.assertRaises(package_inputs.Failure):
            self.bom([(("x", "1.0.0"), ("", Path("/c/x"), False))])

    def test_serial_number_follows_the_contents(self):
        self.assertEqual(self.bom()["serialNumber"], self.bom()["serialNumber"])
        self.assertNotEqual(self.bom()["serialNumber"], self.bom(self.LINKED[1:])["serialNumber"])

    def checkout(self, root, bank=b"spirv", volk="350", export="2" * 40):
        source = Path(root)
        header = source / "third_party/parallel-rdp-standalone/vulkan-headers/include/vulkan"
        header.mkdir(parents=True)
        (source / "third_party/parallel-rdp-standalone/COMMIT").write_text(export + "\n")
        (header / "vulkan_core.h").write_text(
            "#define VK_HEADER_VERSION 278\n"
            "#define VK_HEADER_VERSION_COMPLETE VK_MAKE_API_VERSION(0, 1, 3, VK_HEADER_VERSION)\n"
        )
        native = source / "crates/pinch64-rdp/native/volk"
        native.mkdir(parents=True)
        (native / "volk.h").write_text(f"#define VOLK_HEADER_VERSION {volk}\n")
        generated = source / "crates/pinch64-rdp/generated"
        generated.mkdir(parents=True)
        (generated / "README.md").write_text(
            f"Granite's `slangmosh` at\n`{'1' * 40}` from paraLLEl-RDP\n`{'2' * 40}` with x.\n"
            f"SHA-256 is `{hashlib.sha256(b'spirv').hexdigest()}`.\n"
        )
        (generated / "slangmosh.hpp").write_bytes(bank)
        for notices in package_inputs.NOTICES.values():
            for path, name in notices:
                (source / path).write_text(f"{name} notice\n")
        return source

    def test_native_notices_are_listed_once_with_their_sbom_versions(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = self.checkout(tmp)
            written, rows = {}, []

            def put(name, data):
                # Like player.py, which creates each package file exclusively.
                self.assertNotIn(name, written)
                written[name] = data

            with patch.object(package_inputs, "run", return_value=str(source / "sysroot")):
                package_inputs.collect(source, None, "3" * 40, [], rows, put)
            natives = package_inputs.native_components(source, "3" * 40)
        self.assertEqual(
            {name for name in written if name.startswith("licenses/native/")},
            {f"licenses/native/{name}" for notices in package_inputs.NOTICES.values()
             for _, name in notices},
        )
        for component in natives:
            row = next(r for r in rows if r.startswith(f"| {component['name']} |"))
            self.assertIn(f"| {component['version']} | {component['licenses'][0]['expression']} |", row)
        bank = next(r for r in rows if r.startswith("| paraLLEl-RDP shader bank |"))
        self.assertIn("`licenses/native/parallel-rdp.txt`, `licenses/native/granite.txt`", bank)

    def test_one_notice_name_with_two_sources_fails(self):
        clash = {"native:volk": [("crates/pinch64-rdp/native/volk/LICENSE.md", "parallel-rdp.txt")]}
        with tempfile.TemporaryDirectory() as tmp, patch.dict(package_inputs.NOTICES, clash):
            source = self.checkout(tmp)
            with patch.object(package_inputs, "run", return_value=str(source / "sysroot")):
                with self.assertRaises(package_inputs.Failure):
                    package_inputs.collect(source, None, "3" * 40, [], [], lambda *_: None)

    def test_native_notice_paths_exist_in_the_repository(self):
        root = Path(__file__).resolve().parents[2]
        for notices in package_inputs.NOTICES.values():
            for path, _ in notices:
                self.assertTrue((root / path).is_file(), path)

    def test_native_components_come_from_the_checkout(self):
        with tempfile.TemporaryDirectory() as tmp:
            natives = package_inputs.native_components(self.checkout(tmp), "3" * 40)
        natives = {c["name"]: c for c in natives}
        self.assertEqual(
            sorted(natives),
            ["Granite", "Volk", "Vulkan-Headers", "paraLLEl-RDP shader bank", "parallel-rdp-standalone"],
        )
        self.assertEqual(natives["Vulkan-Headers"]["version"], "1.3.278")
        self.assertEqual(natives["Volk"]["version"], "vulkan-sdk-1.4.350.0")
        self.assertEqual(natives["parallel-rdp-standalone"]["version"], "3" * 40)
        self.assertIn("2" * 40, natives["parallel-rdp-standalone"]["description"])
        self.assertEqual(natives["Granite"]["version"], "1" * 40)
        bank = natives["paraLLEl-RDP shader bank"]
        self.assertEqual(bank["version"], "2" * 40)
        self.assertEqual(bank["hashes"][0]["content"], hashlib.sha256(b"spirv").hexdigest())
        self.assertTrue(all(c["externalReferences"][0]["type"] == "vcs" for c in natives.values()))
        self.assertEqual(
            {f"native:{ref}" for ref in (
                "parallel-rdp-standalone", "granite", "vulkan-headers", "volk", "shader-bank"
            )},
            set(package_inputs.NOTICES),
        )

    def test_native_components_refuse_stale_records(self):
        for args in ({"bank": b"regenerated"}, {"volk": "351"}, {"export": "4" * 40}):
            with self.subTest(args), tempfile.TemporaryDirectory() as tmp:
                with self.assertRaises(package_inputs.Failure):
                    package_inputs.native_components(self.checkout(tmp, **args), "3" * 40)
        with tempfile.TemporaryDirectory() as tmp:
            source = self.checkout(tmp)
            (source / "crates/pinch64-rdp/generated/README.md").write_text("reworded")
            with self.assertRaises(package_inputs.Failure):
                package_inputs.native_components(source, "3" * 40)


class RegistryDir(unittest.TestCase):
    def package(self, path, source="registry+https://github.com/rust-lang/crates.io-index"):
        return {"manifest_path": path, "source": source}

    def test_finds_the_one_crates_io_directory(self):
        packages = [
            self.package("/c/registry/src/index.crates.io-0123/log-0.4.29/Cargo.toml"),
            self.package("/c/registry/src/index.crates.io-0123/zip-9.9.0/Cargo.toml"),
            self.package("/s/crates/pinch64-core/Cargo.toml", None),
        ]
        self.assertEqual(libretro.registry_dir(packages), "index.crates.io-0123")

    def test_refuses_more_than_one(self):
        packages = [
            self.package("/c/registry/src/index.crates.io-0123/log-0.4.29/Cargo.toml"),
            self.package("/c/registry/src/other-4567/zip-9.9.0/Cargo.toml"),
        ]
        with self.assertRaises(libretro.Failure):
            libretro.registry_dir(packages)


@unittest.skipUnless(
    sys.platform == "linux" and all(shutil.which(t) for t in ("cc", "readelf", "objcopy")),
    "needs a Linux C compiler and binutils",
)
class Symbols(unittest.TestCase):
    def library(self, tmp, build_id="sha1"):
        source = Path(tmp) / "core.c"
        source.write_text("int retro_api_version(void) { return 1; }\n")
        library = Path(tmp) / "libcore.so"
        subprocess.run(
            ["cc", "-shared", "-fPIC", "-g", f"-Wl,--build-id={build_id}", "-o", library, source],
            check=True,
        )
        return library

    def sections(self, path):
        return subprocess.run(
            ["readelf", "-SW", path], check=True, text=True, stdout=subprocess.PIPE
        ).stdout

    def test_split_strips_the_core_and_keeps_its_build_id(self):
        with tempfile.TemporaryDirectory() as tmp:
            library = self.library(tmp)
            stripped, debug, build_id = libretro.split_symbols(library, Path(tmp) / "split")
            notes = subprocess.run(
                ["readelf", "-n", stripped], check=True, text=True, stdout=subprocess.PIPE
            ).stdout
            self.assertIn(f"Build ID: {build_id}", notes)
            self.assertEqual(debug.name, build_id[2:] + ".debug")
            self.assertNotRegex(self.sections(stripped), r"\.debug_|\.symtab")
            self.assertIn(".debug_line", self.sections(debug))
            self.assertIn(".symtab", self.sections(debug))

    def test_split_needs_a_build_id(self):
        with tempfile.TemporaryDirectory() as tmp:
            library = self.library(tmp, "none")
            with self.assertRaises(package_inputs.Failure):
                libretro.split_symbols(library, Path(tmp) / "split")

    def test_symbols_archive_records_the_core(self):
        build_id = "ab" + "1" * 38
        manifest = {
            "commit": "c" * 40,
            "source_date_epoch": 1700000000,
            "files": {libretro.CORE_FILE: "d" * 64},
        }
        with tempfile.TemporaryDirectory() as tmp:
            debug = Path(tmp) / "debug"
            debug.write_bytes(b"dwarf")
            digests = []
            for name in ("one", "two"):
                out = Path(tmp) / f"{name}.zip"
                digests.append(
                    libretro.symbols_archive(debug, build_id, manifest, Path(tmp) / name, out)
                )
            with zipfile.ZipFile(out) as zf:
                self.assertEqual(
                    zf.namelist(), [f".build-id/ab/{'1' * 38}.debug", "SYMBOLS.json"]
                )
                record = json.loads(zf.read("SYMBOLS.json"))
        self.assertEqual(digests[0], digests[1])
        self.assertEqual(record["build_id"], build_id)
        self.assertEqual(record["core_sha256"], "d" * 64)
        self.assertEqual(record["debug_sha256"], hashlib.sha256(b"dwarf").hexdigest())


class PeKey(unittest.TestCase):
    def image(self, stamp, size):
        image = bytearray(0x200)
        image[0x3C:0x40] = (0x80).to_bytes(4, "little")
        image[0x80:0x84] = b"PE\0\0"
        image[0x88:0x8C] = stamp.to_bytes(4, "little")
        image[0x98:0x9A] = (0x20B).to_bytes(2, "little")
        image[0x98 + 56:0x98 + 60] = size.to_bytes(4, "little")
        return bytes(image)

    def test_key_is_the_time_stamp_and_image_size(self):
        self.assertEqual(libretro.pe_key(self.image(0x0123ABCD, 0x9A0000)), "0123ABCD9a0000")

    def test_needs_a_pe32_plus_image(self):
        with self.assertRaises(package_inputs.Failure):
            libretro.pe_key(b"MZ" + bytes(0x200))

    @patch.object(libretro, "WINDOWS", True)
    @patch.object(libretro, "CORE_FILE", "pinch64_libretro.dll")
    def test_windows_map_uses_the_symbol_server_key(self):
        self.assertEqual(
            libretro.symbols_path("0123ABCD9a0000"),
            "pinch64_libretro.dll/0123ABCD9a0000/pinch64_libretro.map",
        )


if __name__ == "__main__":
    unittest.main()
