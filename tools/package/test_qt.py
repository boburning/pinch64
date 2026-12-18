# SPDX-License-Identifier: GPL-3.0-or-later
"""Package contract checks without an SDK or display."""

import contextlib
import hashlib
import io
import json
import os
import re
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path, PureWindowsPath
from unittest.mock import patch

import qt


class Candidate(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.info = {"commit": "f" * 40, "source_date_epoch": 1700000000}

    def stage(self, name):
        work = self.root / name
        files = [
            qt.BIN + "qt.conf",
            "qml/QtQuick/Controls/Basic/qmldir",
            qt.PLAYER,
        ]
        if qt.WINDOWS:
            files += ["Qt6Core.dll", "Qt6Quick.dll", "plugins/platforms/qwindows.dll", *qt.MSVC_REQUIRED]
        else:
            files += ["lib/libQt6Core.so.6", "lib/libQt6Quick.so.6", "plugins/platforms/libqxcb.so"]
        for file in files:
            path = work / "stage" / file
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_bytes(file.encode())
        (work / "stage" / qt.PLAYER).chmod(0o755)
        return work

    def package(self, work):
        with contextlib.redirect_stdout(io.StringIO()):
            return qt.pack(work, self.info.copy())

    def test_windows_player_rejects_native_build_paths(self):
        player = self.root / "player.exe"
        roots = [
            (PureWindowsPath("D:/new build"), "/pinch64"),
            (PureWindowsPath("C:/users/builder/.cargo"), "/cargo"),
            (PureWindowsPath("D:/sdk"), "/qt"),
        ]
        for source, encoding, label in [
            (r"C:\Users\Builder\.cargo\registry\src\SDL\src\gpu.h", "utf-8", "/cargo"),
            (r"d:\new build/src\renderer.cpp", "utf-16-le", "/pinch64"),
            ("D:/SDK/include/header.h", "utf-8", "/qt"),
        ]:
            with self.subTest(label=label):
                player.write_bytes(b"MZ\0" + source.encode(encoding) + b"\0\0")
                with self.assertRaisesRegex(qt.Failure, label):
                    qt.check_windows_paths(player, roots)
        player.write_bytes(b"/cargo/registry/src/x.c\0src/renderer.cpp\0D:/sdk-extra/x.h")
        qt.check_windows_paths(player, roots)

    def test_source_excludes_local_edits_and_extra_files(self):
        def git(*args):
            subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)

        git("init", "-q")
        source = self.root / "tracked"
        source.write_bytes(b"original")
        git("add", "--", "tracked")
        git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
            "-c", "commit.gpgSign=false", "-c", "core.hooksPath=/dev/null",
            "commit", "-qm", "initial")
        source.write_bytes(b"edited")
        (self.root / "extra").write_bytes(b"untracked")
        dest = self.root / "export"
        qt.export(self.root, "HEAD", dest)
        self.assertEqual([p.name for p in dest.iterdir()], ["tracked"])
        self.assertEqual((dest / "tracked").read_bytes(), b"original")
        self.assertEqual(source.read_bytes(), b"edited")

    def test_repeatable_roundtrip_records_installed_bytes(self):
        builds = []
        for i, directory in enumerate(["first", "different path"]):
            work = self.stage(directory)
            player = work / "stage" / qt.PLAYER
            os.utime(player, (10000 + i, 10000 + i))
            if not qt.WINDOWS:
                so = work / "stage/lib/libQt6Core.so.6"
                so.rename(so.with_suffix(".6.12.1"))
                so.symlink_to("libQt6Core.so.6.12.1")
            output = self.package(work)
            builds.append(output.read_bytes())
            tree = work / "unpacked"
            manifest = json.loads((tree / "MANIFEST.json").read_bytes())
            self.assertEqual(manifest["commit"], "f" * 40)
            files = manifest["files"]
            self.assertEqual(files[qt.PLAYER]["sha256"], hashlib.sha256(qt.PLAYER.encode()).hexdigest())
            self.assertNotIn("MANIFEST.json", files)
            self.assertEqual((tree / qt.PLAYER).read_bytes(), qt.PLAYER.encode())
            if not qt.WINDOWS:
                self.assertTrue(os.access(tree / qt.PLAYER, os.X_OK))
                self.assertEqual(os.readlink(tree / "lib/libQt6Core.so.6"), "libQt6Core.so.6.12.1")
                with tarfile.open(output) as tar:
                    self.assertEqual(tar.getmember(qt.PLAYER).mode, 0o755)
                    self.assertEqual(tar.getmember(qt.PLAYER).mtime, 1700000000)
        self.assertEqual(builds[0], builds[1])

    @patch.object(qt, "WINDOWS", True)
    @patch.object(qt, "PLAYER", "pinch64.exe")
    @patch.object(qt, "BIN", "")
    def test_windows_zip_has_deployed_runtime_and_not_the_build(self):
        work = self.stage("windows")
        (work / "test.z64").write_bytes(b"test fixture")
        with zipfile.ZipFile(self.package(work)) as z:
            self.assertIn("plugins/platforms/qwindows.dll", z.namelist())
            for name in ("pinch64.exe", "qt.conf", "Qt6Core.dll", "vcruntime140.dll", "msvcp140.dll"):
                self.assertIn(name, z.namelist())
            self.assertNotIn("test.z64", z.namelist())
            self.assertIsNone(z.testzip())

    def test_nested_scan_failure_prevents_completion(self):
        work = self.stage("unreadable")
        layouts = work / "stage/qml/QtQuick/Layouts"
        layouts.mkdir()
        (layouts / "qmldir").write_bytes(b"module QtQuick.Layouts")
        scan = os.scandir

        def unreadable(path):
            if Path(path) == layouts:
                raise PermissionError("Layouts")
            return scan(path)

        with patch.object(os, "scandir", unreadable):
            with self.assertRaisesRegex(PermissionError, "Layouts"):
                self.package(work)
        self.assertEqual(list(work.glob("pinch64-*")), [])

    def test_missing_qt_runtime_rejects_the_candidate(self):
        work = self.stage("missing-runtime")
        runtime = "Qt6Core.dll" if qt.WINDOWS else "lib/libQt6Core.so.6"
        (work / "stage" / runtime).unlink()
        with self.assertRaisesRegex(qt.Failure, "Qt6Core"):
            self.package(work)
        self.assertFalse((work / "unpacked").exists())

    def test_missing_qml_rejects_the_candidate(self):
        work = self.stage("missing")
        (work / "stage/qml/QtQuick/Controls/Basic/qmldir").unlink()
        with self.assertRaisesRegex(qt.Failure, "qmldir"):
            self.package(work)
        self.assertFalse((work / "unpacked").exists())

    @unittest.skipIf(qt.WINDOWS, "Linux shared library links")
    def test_unsafe_and_broken_links(self):
        work = self.stage("links")
        (work / "other").write_bytes(b"other")
        for target in ("../../other", "missing", str(work / "stage/bin/qt.conf")):
            link = work / "stage/lib/another"
            link.symlink_to(target)
            with self.assertRaisesRegex(qt.Failure, "unexpected link"):
                self.package(work)
            link.unlink()

    def test_reject_corrupt_extraction_before_naming_the_archive(self):
        work = self.stage("broken")
        run = subprocess.run

        def damaged(*args, **kwargs):
            run(*args, **kwargs)
            (work / "unpacked" / qt.PLAYER).write_bytes(b"other bytes")

        with patch.object(subprocess, "run", damaged):
            with self.assertRaisesRegex(qt.Failure, "archive mismatch: " + re.escape(qt.PLAYER)):
                self.package(work)
        self.assertEqual(list(work.glob("pinch64-*")), [])


class Inventory(unittest.TestCase):
    # Trimmed from the Qt 6.12.1 SDK's sbom/qtsvg-6.12.1.spdx.json: the module
    # package, one of its targets and a package that is not Qt's.
    SPDX = [
        {
            "name": "{module}",
            "SPDXID": "SPDXRef-Package-{module}-f43523a93382",
            "downloadLocation": "git://code.qt.io/qt/{module}.git@{commit}",
            "versionInfo": "ce2d978+HEAD",
            "licenseConcluded": "NOASSERTION",
        },
        {
            "name": "Svg",
            "SPDXID": "SPDXRef-Package-{module}-qt-module-Svg-f43523a93382",
            "downloadLocation": "git://code.qt.io/qt/{module}.git@{commit}",
            "versionInfo": "6.12.1",
            "licenseConcluded": "LicenseRef-Qt-Commercial OR LGPL-3.0-only OR GPL-2.0-only OR GPL-3.0-only",
        },
        {
            "name": "Mozilla Public Suffix List",
            "SPDXID": "SPDXRef-Package-qtbase-PublicSuffix",
            "downloadLocation": "NOASSERTION",
            "licenseConcluded": "MPL-2.0",
        },
    ]

    def sdk(self, root, sources, modules=qt.QT_MODULES):
        sbom = root / "sbom"
        sbom.mkdir(parents=True)
        for module in modules:
            packages = [self.SPDX[2]] + [
                json.loads(json.dumps(p).replace("{module}", module).replace("{commit}", commit))
                for commit in sources.get(module, ["a" * 40])
                for p in self.SPDX[:2]
            ]
            (sbom / f"{module}-6.12.1.spdx.json").write_text(json.dumps({"packages": packages}))
        return root

    def test_qt_modules_name_their_source_commits(self):
        with tempfile.TemporaryDirectory() as tmp:
            sdk = self.sdk(Path(tmp), {"qtsvg": ["c" * 40]})
            components = {c["name"]: c for c in qt.qt_components(sdk, "6.12.1")}
        self.assertEqual(sorted(components), sorted(qt.QT_MODULES))
        svg = components["qtsvg"]
        refs = {r["type"]: r["url"] for r in svg["externalReferences"]}
        self.assertEqual(svg["version"], "6.12.1")
        self.assertEqual(refs["vcs"], "https://code.qt.io/cgit/qt/qtsvg.git/tag/?h=v6.12.1")
        self.assertIn("records commit " + "c" * 40, svg["description"])
        self.assertEqual(
            refs["distribution"],
            "https://download.qt.io/archive/qt/6.12/6.12.1/submodules/"
            "qtsvg-everywhere-src-6.12.1.tar.xz",
        )
        self.assertEqual(refs["bom"], "qt-sbom/qtsvg-6.12.1.spdx.json")
        self.assertEqual(
            svg["licenses"], [{"expression": "LGPL-3.0-only OR GPL-2.0-only OR GPL-3.0-only"}]
        )

    def test_a_module_without_a_commit_names_its_release_tag(self):
        with tempfile.TemporaryDirectory() as tmp:
            sbom = Path(tmp) / "sbom"
            sbom.mkdir()
            # As in the Qt 6.12.1 MSVC SDK's sbom/qttranslations-6.12.1.spdx.json.
            packages = [
                {"name": "qttranslations", "downloadLocation": "git://code.qt.io/qt/qttranslations.git",
                 "versionInfo": "6.12.1", "licenseConcluded": "NOASSERTION"},
                {"name": "Translations", "downloadLocation": "git://code.qt.io/qt/qttranslations.git",
                 "versionInfo": "6.12.1",
                 "licenseConcluded": "LicenseRef-Qt-Commercial OR BSD-3-Clause"},
                {"name": "CMake", "downloadLocation": "NOASSERTION", "versionInfo": "4.3.2"},
            ]
            (sbom / "qttranslations-6.12.1.spdx.json").write_text(json.dumps({"packages": packages}))
            [component] = qt.qt_components(Path(tmp), "6.12.1", ("qttranslations",))
        refs = {r["type"]: r["url"] for r in component["externalReferences"]}
        self.assertEqual(refs["vcs"], "https://code.qt.io/cgit/qt/qttranslations.git/tag/?h=v6.12.1")
        self.assertEqual(component["licenses"], [{"expression": "BSD-3-Clause"}])

    @unittest.skipIf(qt.WINDOWS, "Linux deployment layout")
    def test_unknown_deployed_libraries_fail(self):
        with tempfile.TemporaryDirectory() as tmp:
            lib = Path(tmp) / "lib"
            lib.mkdir()
            for name in ("libQt6Core.so.6", "libicuuc.so.73.2"):
                (lib / name).write_bytes(b"")
            qt.check_deployed_libraries(Path(tmp))
            (lib / "libGLX_mesa.so.0").write_bytes(b"")
            with self.assertRaisesRegex(qt.Failure, "libGLX_mesa.so.0"):
                qt.check_deployed_libraries(Path(tmp))

    @patch.object(qt, "WINDOWS", True)
    def test_windows_accepts_its_top_level_qt_and_microsoft_libraries_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            for name in ("Qt6Core.dll", "dxil.dll", "vcruntime140.dll", "VCRUNTIME140_1.dll", "msvcp140_atomic_wait.dll", "concrt140.dll"):
                (Path(tmp) / name).write_bytes(b"")
            qt.check_deployed_libraries(Path(tmp))
            for unknown in ("vcruntime1400.dll", "vccorlib140.dll", "msvcp140_other.dll"):
                (Path(tmp) / unknown).write_bytes(b"")
                with self.assertRaisesRegex(qt.Failure, unknown):
                    qt.check_deployed_libraries(Path(tmp))
                (Path(tmp) / unknown).unlink()

    def test_the_runtime_comes_from_the_toolset_family_redistributable(self):
        with tempfile.TemporaryDirectory() as tmp:
            msvc = Path(tmp) / "Redist/MSVC"
            for version, family in (
                ("14.44.35112", "143"), ("14.40.33807", "143"), ("14.52.37025", "145"), ("v143", "143")
            ):
                crt = msvc / version / f"x64/Microsoft.VC{family}.CRT"
                crt.mkdir(parents=True)
                (crt / "vcruntime140.dll").write_bytes(b"")
            env = {"VCToolsVersion": "14.44.35207\\", "VCToolsRedistDir": str(msvc / "14.52.37025") + "\\"}
            self.assertEqual(qt.msvc_redist(env), msvc / "14.44.35112")
            self.assertEqual(qt.msvc_redist({**env, "VCToolsVersion": "14.40.33807"}), msvc / "14.44.35112")
            self.assertEqual(qt.msvc_redist({**env, "VCToolsVersion": "14.52.37013"}), msvc / "14.52.37025")
            with self.assertRaisesRegex(qt.Failure, "14.45 or newer with x64/Microsoft.VC143.CRT"):
                qt.msvc_redist({**env, "VCToolsVersion": "14.45.1"})
            elsewhere = Path(tmp) / "Other/MSVC/14.52.37025"
            elsewhere.mkdir(parents=True)
            for folder in (elsewhere, Path(tmp) / "Missing/MSVC/14.52.37025"):
                with self.assertRaisesRegex(qt.Failure, "Microsoft.VC143.CRT"):
                    qt.msvc_redist({**env, "VCToolsRedistDir": str(folder)})
            with self.assertRaisesRegex(qt.Failure, "MSVC 14.29"):
                qt.msvc_redist({**env, "VCToolsVersion": "14.29.30133"})
            with self.assertRaisesRegex(qt.Failure, "unset"):
                qt.msvc_redist({})

    def test_translations_join_the_modules_when_deployed(self):
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp)
            self.assertEqual(qt.deployed_modules(stage), ("qtbase", "qtdeclarative", "qtsvg"))
            (stage / "translations").mkdir()
            (stage / "translations/qt_de.qm").write_bytes(b"")
            self.assertEqual(qt.deployed_modules(stage)[-1], "qttranslations")

    def test_microsoft_files_are_listed_with_hashes(self):
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp)
            (stage / "dxil.dll").write_bytes(b"dxil")
            (stage / "vcruntime140_1.dll").write_bytes(b"crt")
            (stage / "Qt6Core.dll").write_bytes(b"qt")
            components = qt.microsoft_components(stage)
        self.assertEqual([c["name"] for c in components], ["dxil.dll", "vcruntime140_1.dll"])
        self.assertEqual(
            components[0]["hashes"][0]["content"], hashlib.sha256(b"dxil").hexdigest()
        )

    def test_qt_modules_need_one_source_commit(self):
        for sources in ({"qtbase": []}, {"qtbase": ["a" * 40, "b" * 40]}):
            with tempfile.TemporaryDirectory() as tmp:
                sdk = self.sdk(Path(tmp), sources)
                with self.assertRaises(qt.Failure):
                    qt.qt_components(sdk, "6.12.1")

    def test_qt_modules_need_the_sdk_inventory(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(qt.Failure):
                qt.qt_components(Path(tmp), "6.12.1")

    def test_icu_version_comes_from_the_deployed_libraries(self):
        with tempfile.TemporaryDirectory() as tmp:
            lib = Path(tmp) / "lib"
            lib.mkdir()
            for name in ("libicuuc.so.73", "libicuuc.so.73.2", "libicui18n.so.73.2"):
                (lib / name).write_bytes(b"")
            self.assertEqual(qt.icu_component(Path(tmp))["version"], "73.2")
            (lib / "libicuuc.so.74.1").write_bytes(b"")
            with self.assertRaises(qt.Failure):
                qt.icu_component(Path(tmp))

    def test_sdl_uses_the_lock_checksum(self):
        sdl = {"version": "3.4.22"}
        component = qt.sdl_component(sdl, {("sdl3-src", "3.4.22"): "d" * 64})
        self.assertEqual(component["purl"], "pkg:cargo/sdl3-src@3.4.22")
        self.assertEqual(component["hashes"], [{"alg": "SHA-256", "content": "d" * 64}])


class QtLicenses(unittest.TestCase):
    """--qt-sources: license texts and notices from pinned source archives."""

    PACKAGES = [
        {   # As in the Qt 6.12.1 SDK's qtbase inventory, trimmed.
            "SPDXID": "SPDXRef-Package-qtbase-qt-bundled-3rdparty-module-BundledLibpng-9d46830746b6",
            "name": "BundledLibpng",
            "versionInfo": "1.6.59",
            "licenseConcluded": "Libpng AND libpng-2.0",
            "copyrightText": "Copyright (c) 2000-2026 Cosmin Truta",
        },
        {
            "SPDXID": "SPDXRef-Package-qtbase-qt-module-Core-9d46830746b6",
            "name": "Core",
            "versionInfo": "6.12.1",
            "licenseConcluded": "LicenseRef-Qt-Commercial OR LGPL-3.0-only"
            " OR GPL-2.0-only OR GPL-3.0-only",
            "copyrightText": "NOASSERTION",
        },
        {
            "SPDXID": "SPDXRef-Package-qtbase-system-3rdparty-WrapZLIB-9d46830746b6",
            "name": "WrapSystemZLIB",
            "licenseConcluded": "Zlib",
        },
    ]
    FILES = {
        f"LICENSES/{name}.txt": name.encode()
        for name in (
            "Libpng", "libpng-2.0", "LGPL-3.0-only", "GPL-2.0-only",
            "GPL-3.0-only", "LicenseRef-Qt-Commercial", "Zlib",
        )
    }

    def archive(self, directory, module, files):
        path = directory / f"{module}-everywhere-src-6.12.1.tar.xz"
        with tarfile.open(path, "w:xz") as tar:
            for name, data in files.items():
                info = tarfile.TarInfo(f"{module}-everywhere-src-6.12.1/{name}")
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
        return path

    def licenses(self, tmp, packages, files, extracted=()):
        tmp = Path(tmp)
        (tmp / "sdk/sbom").mkdir(parents=True)
        document = {"packages": packages, "hasExtractedLicensingInfos": list(extracted)}
        (tmp / "sdk/sbom/qtbase-6.12.1.spdx.json").write_text(json.dumps(document))
        sources = tmp / "sources"
        sources.mkdir()
        path = self.archive(sources, "qtbase", files)
        written = {}
        pins = {"6.12.1": {"qtbase": hashlib.sha256(path.read_bytes()).hexdigest()}}
        with patch.dict(qt.QT_SOURCES, pins):
            archives = qt.qt_licenses(
                tmp / "sdk", "6.12.1", ("qtbase",), sources, written.__setitem__
            )
        return archives, written

    def test_texts_and_notices_come_from_the_inventory_and_archive(self):
        with tempfile.TemporaryDirectory() as tmp:
            archives, written = self.licenses(tmp, self.PACKAGES, self.FILES)
        self.assertEqual(list(archives), ["qtbase-everywhere-src-6.12.1.tar.xz"])
        self.assertEqual(sorted(written), [
            "licenses/Qt/GPL-2.0-only.txt", "licenses/Qt/GPL-3.0-only.txt",
            "licenses/Qt/LGPL-3.0-only.txt", "licenses/Qt/Libpng.txt",
            "licenses/Qt/NOTICES.md", "licenses/Qt/libpng-2.0.txt",
        ])
        notices = written["licenses/Qt/NOTICES.md"].decode()
        self.assertIn("- BundledLibpng 1.6.59: Libpng AND libpng-2.0", notices)
        self.assertIn("  Copyright (c) 2000-2026 Cosmin Truta", notices)
        self.assertNotIn("WrapSystemZLIB", notices)

    def test_extracted_texts_fill_in_for_license_refs(self):
        package = dict(self.PACKAGES[0], licenseConcluded="LicenseRef-PCRE2")
        extracted = [{"licenseId": "LicenseRef-PCRE2", "extractedText": "PCRE2 terms"}]
        with tempfile.TemporaryDirectory() as tmp:
            _, written = self.licenses(tmp, [package], {}, extracted)
        self.assertEqual(written["licenses/Qt/LicenseRef-PCRE2.txt"], b"PCRE2 terms")
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(qt.Failure, "LicenseRef-PCRE2"):
                self.licenses(tmp, [package], {})

    def test_license_ids_of_expressions(self):
        self.assertEqual(
            qt.license_ids("(LGPL-3.0-only OR GPL-2.0-or-later) AND GPL-2.0-only"
                           " WITH Linux-syscall-note"),
            {"LGPL-3.0-only", "GPL-2.0-or-later", "GPL-2.0-only", "Linux-syscall-note"},
        )

    def test_acknowledgements_and_names_join_the_notices(self):
        package = dict(
            self.PACKAGES[0], name="BundledLibjpeg", licenseConcluded="IJG AND BSD-3-Clause",
            comment="\nCMake target name: BundledLibjpeg\n    Name: LibJPEG-turbo\n",
        )
        files = {"LICENSES/IJG.txt": b"ijg", "LICENSES/BSD-3-Clause.txt": b"bsd"}
        with tempfile.TemporaryDirectory() as tmp:
            _, written = self.licenses(tmp, [package], files)
        notices = written["licenses/Qt/NOTICES.md"].decode()
        self.assertIn("based in part on the work of the Independent JPEG Group", notices)
        self.assertIn("- BundledLibjpeg (LibJPEG-turbo) 1.6.59: IJG AND BSD-3-Clause", notices)

    def test_a_text_can_come_from_another_module(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            (tmp / "sdk/sbom").mkdir(parents=True)
            sources = tmp / "sources"
            sources.mkdir()
            pins = {}
            for module, files in (("qtbase", {}), ("qtsvg", {"LICENSES/HPND.txt": b"hpnd"})):
                package = dict(self.PACKAGES[0], licenseConcluded="HPND")
                document = {"packages": [package] if module == "qtbase" else []}
                (tmp / f"sdk/sbom/{module}-6.12.1.spdx.json").write_text(json.dumps(document))
                path = self.archive(sources, module, files)
                pins[module] = hashlib.sha256(path.read_bytes()).hexdigest()
            written = {}
            with patch.dict(qt.QT_SOURCES, {"6.12.1": pins}):
                qt.qt_licenses(
                    tmp / "sdk", "6.12.1", ("qtbase", "qtsvg"), sources, written.__setitem__
                )
        self.assertEqual(written["licenses/Qt/HPND.txt"], b"hpnd")

    def test_icu_license_comes_from_the_pinned_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "icu4c-73_2-src.tgz"
            with tarfile.open(path, "w:gz") as tar:
                info = tarfile.TarInfo("icu/LICENSE")
                info.size = 3
                tar.addfile(info, io.BytesIO(b"icu"))
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            with patch.dict(qt.ICU_SOURCES, {"73.2": (path.name, digest)}):
                self.assertEqual(
                    qt.icu_license("73.2", Path(tmp)), (path.name, digest, b"icu")
                )
            with patch.dict(qt.ICU_SOURCES, {"73.2": (path.name, "0" * 64)}):
                with self.assertRaisesRegex(qt.Failure, "expected the ICU"):
                    qt.icu_license("73.2", Path(tmp))

    def test_an_unpinned_or_changed_archive_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            sources = Path(tmp)
            self.archive(sources, "qtbase", {"README": b"x"})
            with self.assertRaisesRegex(qt.Failure, "expected the qtbase"):
                qt.qt_source("6.12.1", "qtbase", sources)
            with self.assertRaisesRegex(qt.Failure, "no pinned"):
                qt.qt_source("6.12.2", "qtbase", sources)


if __name__ == "__main__":
    unittest.main()
