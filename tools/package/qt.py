#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build, package and check a local x64 Qt player candidate. See README.md."""

import argparse
import datetime
import gzip
import hashlib
import json
import os
import platform
import re
import stat
import subprocess
import sys
import tarfile
import zipfile
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from package_inputs import (
    Failure,
    build_variables,
    collect,
    crates,
    cyclonedx,
    lock_checksums,
    metadata,
    native_components,
    run,
)

WINDOWS = sys.platform == "win32"
TARGET = "x86_64-pc-windows-msvc" if WINDOWS else "x86_64-unknown-linux-gnu"
PLAYER = "pinch64.exe" if WINDOWS else "bin/pinch64"
# The folder that holds the player, its qt.conf and, on Windows, its DLLs.
BIN = "" if WINDOWS else "bin/"
RENDERER = "third_party/parallel-rdp-standalone"
REPO = Path(__file__).resolve().parents[2]
QT_MODULES = ("qtbase", "qtdeclarative", "qtsvg")
QT_LICENSE = "LGPL-3.0-only OR GPL-2.0-only OR GPL-3.0-only"
# The open-source terms the SDK's SPDX documents give modules outside QT_LICENSE.
QT_MODULE_LICENSES = {"qttranslations": "BSD-3-Clause"}
# Upstream source archives of the deployed Qt 6.12.1 modules and of the ICU
# release the Linux SDK ships, by SHA-256 (Qt's md5sums.txt and ICU's
# SHASUM512.txt agree with them). --qt-sources takes them from a directory.
QT_SOURCES = {
    "6.12.1": {
        "qtbase": "cd837bb9fd631e20439a04eaa0c2f252f19ad92fdf5adf10229d0fbc2fab2d53",
        "qtdeclarative": "91853e52d7ba958bfd85ea46b5efcf4a3b28b02e7bcd0e7c97a7b797ed6d1ecc",
        "qtsvg": "6a7157a9a0556a129ae6582c7fbe57a0d6c0b83083cfcbd38d5d4a93b30c46e1",
        "qttranslations": "5d537a0b849df9a0586fb20435ce232bc3e21e95025134f6ea8f5cc19622158a",
    },
}
ICU_SOURCES = {
    "73.2": (
        "icu4c-73_2-src.tgz",
        "818a80712ed3caacd9b652305e01afc7fa167e6f2e94996da44b90c2ab604ce1",
    ),
}
# Statements that a license requires in the documentation, beyond its text.
ACKNOWLEDGEMENTS = {
    "IJG": "This software is based in part on the work of the Independent JPEG Group.",
    # The year range of the FreeType rasterizer Qt bundles, per its inventory.
    "FTL": "Portions of this software are copyright \u00a9 2000-2016 The FreeType Project"
    " (www.freetype.org). All rights reserved.",
    "Imlib2": "This software uses code from Imlib2 (Qt's smooth scaling algorithm).",
}
# Microsoft files windeployqt places beside the Windows player.
MICROSOFT_FILES = ("d3dcompiler_47.dll", "dxcompiler.dll", "dxil.dll")
# The Visual C++ runtime DLLs CMake's InstallRequiredSystemLibraries places
# beside it, and the two the player itself needs.
MSVC_RUNTIME = re.compile(
    r"(msvcp140(_1|_2|_atomic_wait|_codecvt_ids)?|vcruntime140(_1)?|concrt140)\.dll", re.IGNORECASE
)
MSVC_REQUIRED = ("vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll")


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def export(repo, revision, dest):
    """Copy committed files without including local changes or ignored files."""
    data = subprocess.check_output(["git", "archive", "--format=tar", revision], cwd=repo)
    dest.mkdir(exist_ok=True)
    subprocess.run(["tar", "-xf", "-"], cwd=dest, input=data, check=True)


def msvc_redist(environ):
    """The newest Visual C++ redistributable folder with the CRT of the
    developer shell's toolset family, such as Microsoft.VC143.CRT for MSVC
    14.44, and at least the toolset's minor version. A newer Visual Studio's
    default redistributable (VCToolsRedistDir) can hold only a later family,
    so look beside it."""
    tools = re.fullmatch(r"14\.((\d)\d*)\.\d+\\?", environ.get("VCToolsVersion", ""))
    redist = environ.get("VCToolsRedistDir", "").rstrip("\\/")
    if not tools or not redist:
        raise Failure(
            f"VCToolsVersion ({environ.get('VCToolsVersion')!r}) or VCToolsRedistDir is unset: use"
            " a Visual Studio x64 developer shell with the MSVC 14.44 tools and the C++"
            " redistributable installed"
        )
    # MSVC 14.3x and 14.4x share the v143 runtime; 14.5x is v145.
    family = {"3": "143", "4": "143", "5": "145"}.get(tools.group(2))
    if not family:
        raise Failure(f"unknown Visual C++ runtime family for MSVC {environ['VCToolsVersion']}")
    crt = f"x64/Microsoft.VC{family}.CRT"
    parent = Path(redist).parent
    found = {}
    if parent.is_dir():
        for folder in parent.iterdir():
            version = re.fullmatch(r"14\.(\d+)\.\d+", folder.name)
            # The runtime must be at least as new as the toolset's minor version.
            if version and int(version.group(1)) >= int(tools.group(1)) and (
                folder / crt / "vcruntime140.dll"
            ).is_file():
                found[tuple(int(n) for n in folder.name.split("."))] = folder
    if not found:
        raise Failure(
            f"no Visual C++ redistributable 14.{tools.group(1)} or newer with {crt} beside {redist}"
        )
    return found[max(found)]


def check_windows_paths(player, roots):
    """Check the staged image, including native narrow and wide __FILE__ strings."""
    # cl may keep either separator, even in a single path. Also account for
    # drive-letter case and the Windows code page of narrow C strings.
    image = player.read_bytes().lower().replace(b"\\", b"/")
    encodings = ["utf-8", "utf-16-le"]
    if sys.platform == "win32":
        encodings.append("mbcs")
    for path, label in roots:
        prefix = path.as_posix().rstrip("/") + "/"
        for encoding in encodings:
            key = prefix.encode(encoding, errors="replace").lower().replace(b"\\", b"/")
            if key in image:
                raise Failure(f"player contains a local source path for {label}")


def build(repo, revision, sdk, work, tests):
    if not (repo / RENDERER / ".git").exists():
        raise Failure(f"first run git submodule update --init {RENDERER}")
    commit = run(
        ["git", "rev-parse", "--verify", "--end-of-options", revision + "^{commit}"], repo
    ).strip()
    renderer = run(["git", "rev-parse", f"{commit}:{RENDERER}"], repo).strip()
    epoch = int(run(["git", "show", "-s", "--format=%ct", commit], repo))
    if not (sdk / "lib/cmake/Qt6/Qt6Config.cmake").is_file():
        raise Failure(f"{sdk}: expected the native Qt SDK prefix")
    source, build_dir, stage = work / "src", work / "build", work / "stage"
    work.mkdir(parents=True)
    export(repo, commit, source)
    export(repo / RENDERER, renderer, source / RENDERER)

    env = build_variables(os.environ)
    # Keep the job cap for the Cargo invocation nested inside the Ninja build.
    if "CARGO_BUILD_JOBS" in os.environ:
        env["CARGO_BUILD_JOBS"] = os.environ["CARGO_BUILD_JOBS"]
    env["SOURCE_DATE_EPOCH"] = str(epoch)
    # The SDK, generator and Release options come from this recipe.
    for key in ("CMAKE_TOOLCHAIN_FILE", "CMAKE_PROJECT_INCLUDE", "QT_HOST_PATH"):
        env.pop(key, None)
    # Keep build-local source paths out of panic and native location strings.
    cargo_home = Path(env.get("CARGO_HOME") or Path.home() / ".cargo").resolve()
    roots = [(work, "/pinch64"), (cargo_home, "/cargo"), (sdk, "/qt")]
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(
        f"--remap-path-prefix={path}={label}" for path, label in roots
    )
    if WINDOWS:
        for key in ("CL", "_CL_", "LINK", "_LINK_"):
            env.pop(key, None)
        # Rust's maps cannot reach SDL's nested CMake build or the renderer
        # compiled by cc. Send the same roots to cl in both builds.
        env["CARGO_HOME"] = str(cargo_home)
        env["CL"] = subprocess.list2cmdline(
            [f"/d1trimfile:{path}{os.sep}" for path, _ in roots]
        )
        if len(env["CL"]) > 1024:
            raise Failure("use shorter SDK, Cargo and build paths for the MSVC CL limit")
    else:
        if any(c.isspace() for path, _ in roots for c in str(path)):
            raise Failure("use SDK, Cargo and build paths without whitespace")
        env["CFLAGS"] = env["CXXFLAGS"] = " ".join(
            f"-ffile-prefix-map={path}={label}" for path, label in roots
        )
    env["PATH"] = str(sdk / "bin") + os.pathsep + env["PATH"]
    if run(["rustc", "--print", "host-tuple"], source, env).strip() != TARGET:
        raise Failure(f"expected a native {TARGET} toolchain")
    flags = [
        "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Release", "-DPINCH64_QT_NATIVE_CPU=OFF",
        "-DPINCH64_QT_TESTS=" + ("ON" if tests else "OFF"),
    ]
    if WINDOWS:
        # Keep CMake's machine and Release settings when requesting a
        # content-derived PE stamp instead of the time of the final link.
        flags.append("-DCMAKE_EXE_LINKER_FLAGS_INIT=/Brepro")
    host = [f"-DQt6_ROOT={sdk}"]
    if WINDOWS:
        # Ship the runtime of the pinned toolset's family, not whichever
        # Visual Studio redistributable CMake would find first on the host.
        # Like the SDK, its location stays out of the recorded options; its
        # version is recorded below.
        redist = msvc_redist(os.environ)
        print(f"qt.py: Visual C++ runtime from {redist}", flush=True)
        host.append("-DMSVC_REDIST_DIR=" + redist.as_posix())
    for cmd in (
        ["cmake", "-S", "frontend/qt", "-B", build_dir, *host, *flags],
        ["cmake", "--build", build_dir],
        ["cmake", "--install", build_dir, "--prefix", stage],
    ):
        subprocess.run(cmd, cwd=source, env=env, check=True)
    cache = {}
    for line in (build_dir / "CMakeCache.txt").read_text(encoding="utf-8").splitlines():
        key, found, value = line.partition("=")
        if found and not key.startswith(("//", "#")):
            cache[key.split(":")[0]] = value
    if (
        Path(cache.get("Qt6_DIR", "")).resolve() != sdk / "lib/cmake/Qt6"
        or cache.get("PINCH64_QT_NATIVE_CPU") != "OFF"
    ):
        raise Failure("check the configured SDK and CPU selection")
    qtpaths = sdk / "bin" / ("qtpaths.exe" if WINDOWS else "qtpaths")
    info = {
        "format": "pinch64-qt-candidate/v1",
        "commit": commit,
        "parallel_rdp_export": renderer,
        "source_date_epoch": epoch,
        "recipe_sha256": {
            name: sha256(Path(__file__).with_name(name))
            for name in ("qt.py", "package_inputs.py", "PLAYER.md")
        },
        "target": TARGET,
        "cmake_options": flags,
        "source_paths": "rustc roots remapped to /pinch64, /cargo, /qt",
        "cpu": "reference",
        "native_rsp_default": True,
        "rustc": run(["rustc", "--version"], source, env).strip(),
        "cargo": run(["cargo", "--version"], source, env).strip(),
        "cmake": run(["cmake", "--version"], source, env).splitlines()[0],
        "ninja": run(["ninja", "--version"], source, env).strip(),
        "qt": run([qtpaths, "--qt-version"], source, env).strip(),
        "python": platform.python_version(),
        "zlib": zlib.ZLIB_RUNTIME_VERSION,
    }
    if WINDOWS:
        if "/Brepro" not in cache.get("CMAKE_EXE_LINKER_FLAGS", "").split():
            raise Failure("missing /Brepro in the Windows linker flags")
        check_windows_paths(stage / PLAYER, roots)
        info["source_paths"] += ", native roots trimmed by cl /d1trimfile"
        info["msvc_tools"] = os.environ.get("VCToolsVersion", "unavailable")
        info["msvc_redist"] = Path(cache.get("MSVC_REDIST_DIR", "")).name or "unavailable"
        info["windows_sdk"] = os.environ.get("WindowsSDKVersion", "unavailable")
    else:
        info["cxx"] = run([cache["CMAKE_CXX_COMPILER"], "--version"], source, env).splitlines()[0]
    return info, env


def notices(work, sdk, info, env, qt_sources=None):
    source, stage = work / "src", work / "stage"

    def put(name, data):
        path = stage / name
        path.parent.mkdir(exist_ok=True, parents=True)
        with path.open("xb") as f:
            f.write(data)

    put("LICENSE", (source / "LICENSE").read_bytes())
    project = f"https://github.com/boburning/pinch64/blob/{info['commit']}"
    copying = (source / "COPYING.md").read_bytes().replace(b"](docs/", f"]({project}/docs/".encode())
    put("COPYING.md", copying)
    put("PLAYER.md", Path(__file__).with_name("PLAYER.md").read_bytes())
    packages = metadata(source, env, "--filter-platform", TARGET, "--features", "pinch64-qt/player")
    linked = crates(source, env, TARGET, ["-p", "pinch64-qt", "--features", "player"], packages)
    rows = [
        "# Pinch64 Qt player",
        "",
        "Third-party components of this player package.",
        "Pinch64 is GPL-3.0-or-later. See LICENSE, COPYING.md and PLAYER.md.",
        f"Source https://github.com/boburning/pinch64/tree/{info['commit']}",
        f"Renderer https://github.com/Themaister/parallel-rdp-standalone/tree/{info['parallel_rdp_export']}",
        "Rust crates and SDL come from crates.io at the versions in Cargo.lock.",
        "",
        "| Component | Version | License | Texts |",
        "| --- | --- | --- | --- |",
    ]
    info["missing_license_texts"], rustc = collect(
        source, env, info["parallel_rdp_export"], linked, rows, put
    )
    # SDL is statically linked via a build dependency, outside Cargo's normal edges.
    versions = [p for p in packages if p["name"] == "sdl3-src"]
    if len(versions) != 1:
        raise Failure("check the SDL source version and licenses")
    sdl = versions[0]
    root = Path(sdl["manifest_path"]).parent / "SDL"
    for name in (
        "LICENSE.txt",
        "src/video/yuv2rgb/LICENSE",
        "src/hidapi/AUTHORS.txt",
        "src/hidapi/LICENSE.txt",
        "src/hidapi/LICENSE-gpl3.txt",
    ):
        put("licenses/SDL/" + name, (root / name).read_bytes())
    rows.append(f"| SDL | {sdl['version']} | Zlib, yuv2rgb BSD-3-Clause, HIDAPI GPL-3.0 | licenses/SDL/ |")
    checksums = lock_checksums((source / "Cargo.lock").read_text(encoding="utf-8"))
    components = native_components(source, info["parallel_rdp_export"])
    components.append(sdl_component(sdl, checksums))
    check_deployed_libraries(stage)
    modules = deployed_modules(stage)
    qt_parts = qt_components(sdk, info["qt"], modules)
    components += qt_parts
    if WINDOWS:
        components += microsoft_components(stage)
    else:
        components.append(icu_component(stage))
    put("SBOM.cdx.json", cyclonedx(
        "Pinch64 Qt player", info["commit"], PLAYER, sha256(stage / PLAYER), linked,
        checksums, components, rustc, info["source_date_epoch"], kind="application",
    ))
    rows.append(
        "\nThe renderer build applies the patches in crates/pinch64-rdp/native. The shader"
        " bank's patches, including the SPIRV-Tools optimizer patch it was generated with,"
        " are in crates/pinch64-rdp/generated."
    )
    if not WINDOWS:
        rows.append("\nThe Linux build applies the PulseAudio and PipeWire patches in crates/pinch64-sdl.")

    # Keep the upstream component inventory distinct from the files deployed by Qt.
    for module in modules:
        spdx = sdk / "sbom" / f"{module}-{info['qt']}.spdx.json"
        put("qt-sbom/" + spdx.name, spdx.read_bytes())
    rows += ["", "## Qt sources", ""] + [
        f"- {c['name']} {c['version']}: {c['description']} Source: "
        + next(r["url"] for r in c["externalReferences"] if r["type"] == "distribution")
        for c in qt_parts
    ]
    configs = sorted(
        p.name for p in sdk.glob("config_*")
        if p.name.removeprefix("config_").partition(".")[0] in modules
    )
    for name in configs:
        put("qt-sbom/" + name, (sdk / name).read_bytes())
    if qt_sources is None:
        rows += [
            "",
            "This build was made without --qt-sources, so it holds neither the Qt",
            "license texts nor the notices of the third-party code Qt bundles.",
        ]
        info["qt_sources"] = None
    else:
        info["qt_sources"] = qt_licenses(sdk, info["qt"], modules, qt_sources, put)
        if not WINDOWS:
            icu = next(c for c in components if c["bom-ref"] == "icu")
            name, digest, data = icu_license(icu["version"], qt_sources)
            info["qt_sources"][name] = digest
            put("licenses/ICU/LICENSE", data)
        rows += [
            "",
            "Qt is used under the GNU LGPL version 3 (licenses/Qt/LGPL-3.0-only.txt with",
            "LICENSE, the GNU GPL version 3)"
            + ("; Qt's translations are BSD-3-Clause" if "qttranslations" in modules else "")
            + ". licenses/Qt/NOTICES.md lists the components in the deployed modules' SDK",
            "inventories, except system libraries, with their licenses, copyrights and",
            "required acknowledgements, and licenses/Qt/ holds those license texts."
            + (" ICU, which this package ships, has licenses/ICU/LICENSE." if not WINDOWS else ""),
            "These Qt source archives, checked by SHA-256, are the corresponding Qt source:",
            "",
        ] + [
            f"- {name} {digest}" for name, digest in sorted(info["qt_sources"].items())
            if not name.startswith("icu4c-")
        ]
        rows += [
            f"\nICU's upstream release source, offered for convenience: {name} {digest}"
            for name, digest in sorted(info["qt_sources"].items()) if name.startswith("icu4c-")
        ]
        if configs:
            rows.append(
                "\nqt-sbom/ " + ", ".join(configs) + " record how Qt configured its binaries."
            )
    rows += [
        "",
        "## Shared libraries",
        "",
        f"Qt {info['qt']} uses replaceable shared libraries and plugins.",
        "MANIFEST.json identifies the files included. The SDK inventories in qt-sbom/",
        "also describe components that may be absent from the installed player.",
        "PLAYER.md explains how to replace the Qt libraries. A release that",
        "distributes this package also offers the corresponding Pinch64 source",
        "and links to the release that offers the Qt sources above"
        + (" and ICU's." if not WINDOWS else "."),
        "See docs/DEPENDENCIES.md in the source.",
    ]
    put("THIRD_PARTY.md", ("\n".join(rows) + "\n").encode())


def sdl_component(sdl, checksums):
    """SDL, built from the sdl3-src crate and linked into the player."""
    purl = f"pkg:cargo/sdl3-src@{sdl['version'].replace('+', '%2B')}"
    component = {
        "type": "library",
        "bom-ref": purl,
        "name": "SDL",
        "version": sdl["version"],
        "purl": purl,
        "description": "SDL 3 from the sdl3-src crate, linked statically. yuv2rgb is"
        " BSD-3-Clause; HIDAPI is used under GPL-3.0.",
        "licenses": [{"expression": "Zlib AND BSD-3-Clause AND GPL-3.0-only"}],
    }
    if ("sdl3-src", sdl["version"]) in checksums:
        component["hashes"] = [
            {"alg": "SHA-256", "content": checksums[("sdl3-src", sdl["version"])]}
        ]
    return component


def check_deployed_libraries(stage):
    """Fail on a shared library in bin/ (Windows) or lib/ (Linux) that is not
    a Qt, ICU (Linux) or known Microsoft file, so the SBOM cannot silently
    miss one. Qt's plugins and QML modules are not checked here."""
    if WINDOWS:
        found = [p for p in stage.glob("*.dll")]
        known = [lambda n: n.startswith("Qt6"), lambda n: n in MICROSOFT_FILES, MSVC_RUNTIME.fullmatch]
    else:
        found = [p for p in (stage / "lib").glob("*.so*")]
        known = [lambda n: n.startswith(("libQt6", "libicu"))]
    unknown = sorted(p.name for p in found if not any(k(p.name) for k in known))
    if unknown:
        raise Failure(f"the SBOM does not describe these deployed libraries: {unknown}")


def qt_source(version, module, directory):
    """The pinned upstream source archive of a Qt module, checked."""
    pinned = QT_SOURCES.get(version, {}).get(module)
    if pinned is None:
        raise Failure(f"no pinned {module} {version} source archive")
    path = directory / f"{module}-everywhere-src-{version}.tar.xz"
    if not path.is_file() or sha256(path) != pinned:
        raise Failure(f"{path}: expected the {module} {version} source, sha256 {pinned}")
    return path, pinned


def license_ids(expression):
    """The license identifiers of an SPDX expression."""
    return set(re.findall(r"[A-Za-z0-9.+-]+", expression)) - {
        "AND", "OR", "WITH", "NOASSERTION", "NONE",
    }


def qt_licenses(sdk, version, modules, directory, put):
    """Put the license texts and the notices of every component the deployed
    modules' SDK inventories list (system libraries aside) under
    licenses/Qt/, taking texts from the pinned source archives. Qt is used
    under its open-source terms, so the commercial license is left out.
    Returns the source archives by name and SHA-256."""
    texts, notices, archives, extracted, wanted = {}, ["# Qt components", ""], {}, {}, set()
    paths = []
    for module in modules:
        path, digest = qt_source(version, module, directory)
        paths.append(path)
        archives[path.name] = digest
    for module, path in zip(modules, paths):
        spdx = json.loads((sdk / "sbom" / f"{module}-{version}.spdx.json").read_text(encoding="utf-8"))
        for entry in spdx.get("hasExtractedLicensingInfos", []):
            extracted.setdefault(entry["licenseId"], entry["extractedText"].encode())
        notices += [f"## {module} {version}", ""]
        for package in spdx["packages"]:
            if "-system-" in package["SPDXID"]:
                continue
            expression = package.get("licenseConcluded", "NOASSERTION")
            wanted |= license_ids(expression) - {"LicenseRef-Qt-Commercial"}
            title = re.search(r"^\s*Name: (.+)$", package.get("comment", ""), re.M)
            name = package["name"] + (f" ({title[1].strip()})" if title else "")
            notices.append(
                f"- {name} {package.get('versionInfo', '')}: {expression}".rstrip()
            )
            copyright_ = package.get("copyrightText", "NOASSERTION")
            if copyright_ not in ("NOASSERTION", "NONE"):
                notices += ["  " + line for line in copyright_.strip().splitlines()]
        notices.append("")
    # A module's inventory can name a license whose text another module holds.
    for module, path in zip(modules, paths):
        prefix = f"{module}-everywhere-src-{version}/LICENSES/"
        with tarfile.open(path) as tar:
            for member in tar:
                name = member.name.removeprefix(prefix)
                if member.isfile() and name != member.name and name.endswith(".txt"):
                    if name[:-4] in wanted - texts.keys():
                        texts[name[:-4]] = tar.extractfile(member).read()
    for license_id in sorted(wanted - texts.keys()):
        if license_id not in extracted:
            raise Failure(f"no license text for {license_id} in the Qt sources")
        texts[license_id] = extracted[license_id]
    statements = [ACKNOWLEDGEMENTS[i] for i in sorted(wanted & ACKNOWLEDGEMENTS.keys())]
    if statements:
        notices[2:2] = ["## Acknowledgements", ""] + statements + [""]
    for license_id, text in sorted(texts.items()):
        put(f"licenses/Qt/{license_id}.txt", text)
    put("licenses/Qt/NOTICES.md", ("\n".join(notices)).encode())
    return archives


def icu_license(version, directory):
    """ICU's license text from its pinned source release."""
    name, pinned = ICU_SOURCES.get(version, (None, None))
    if name is None:
        raise Failure(f"no pinned ICU {version} source archive")
    path = directory / name
    if not path.is_file() or sha256(path) != pinned:
        raise Failure(f"{path}: expected the ICU {version} source, sha256 {pinned}")
    with tarfile.open(path) as tar:
        try:
            return name, pinned, tar.extractfile("icu/LICENSE").read()
        except KeyError:
            raise Failure(f"{path}: no icu/LICENSE") from None


def deployed_modules(stage):
    """The Qt modules whose files the deployment placed beside the player:
    the three the player links, and Qt's translations where deployed."""
    if any((stage / "translations").glob("*.qm")):
        return (*QT_MODULES, "qttranslations")
    return QT_MODULES


def qt_components(sdk, version, modules=QT_MODULES):
    """The Qt modules deployed beside the player, with their release tag and
    the source commit the SDK's own SPDX document records, if any. The
    license covers Qt's own code;
    the SPDX document, shipped in qt-sbom/, lists the third-party code each
    module bundles and its licenses."""
    components = []
    for module in modules:
        spdx = sdk / "sbom" / f"{module}-{version}.spdx.json"
        if not spdx.is_file():
            raise Failure(f"{spdx}: the SDK needs its SBOM to name the {module} source")
        packages = json.loads(spdx.read_text(encoding="utf-8"))["packages"]
        repository = f"git://code.qt.io/qt/{module}.git"
        sources = {
            p["downloadLocation"] for p in packages
            if p.get("downloadLocation", "").partition("@")[0] == repository
        }
        if len(sources) != 1:
            raise Failure(f"{spdx}: expected one {module} source location")
        commit = sources.pop().partition("@")[2]
        # The public release tag can differ from the commit the SDK records
        # (qtdeclarative 6.12.1: only dependencies.yaml), so link the tag.
        recorded = (
            f"; the SDK's SPDX document records commit {commit}" if commit
            else "; the SDK's SPDX document records no commit"
        )
        built = f"{module} v{version}{recorded}"
        vcs = f"https://code.qt.io/cgit/qt/{module}.git/tag/?h=v{version}"
        release = ".".join(version.split(".")[:2])
        components.append({
            "type": "library",
            "bom-ref": f"qt:{module}",
            "name": module,
            "version": version,
            "cpe": f"cpe:2.3:a:qt:qt:{version}:*:*:*:*:*:*:*",
            "description": f"Files built from {built}. The license"
            " covers Qt's own code; the bundled third-party code and its licenses are"
            f" in qt-sbom/{spdx.name}.",
            "licenses": [{"expression": QT_MODULE_LICENSES.get(module, QT_LICENSE)}],
            "externalReferences": [
                {"type": "vcs", "url": vcs},
                {
                    "type": "distribution",
                    "url": "https://download.qt.io/archive/qt/"
                    f"{release}/{version}/submodules/{module}-everywhere-src-{version}.tar.xz",
                },
                {"type": "bom", "url": f"qt-sbom/{spdx.name}"},
            ],
        })
    return components


def icu_component(stage):
    """The ICU libraries deployed beside Qt on Linux."""
    versions = {
        path.name.removeprefix("libicuuc.so.")
        for path in (stage / "lib").glob("libicuuc.so.*.*")
    }
    if len(versions) != 1:
        raise Failure("expected one deployed ICU version beside the Qt libraries")
    version = versions.pop()
    return {
        "type": "library",
        "bom-ref": "icu",
        "name": "ICU",
        "version": version,
        "cpe": f"cpe:2.3:a:icu-project:international_components_for_unicode:{version}:*:*:*:*:*:*:*",
        "description": "Shared libraries from the Qt SDK's ICU archive, Qt's build of"
        f" the ICU {version} release.",
        "licenses": [{"license": {"name": "ICU license (Unicode-DFS-2016 and others)"}}],
        "externalReferences": [
            {"type": "website", "url": "https://icu.unicode.org/"},
            {
                "type": "distribution",
                "url": "https://github.com/unicode-org/icu/releases/tag/release-"
                + version.replace(".", "-"),
            },
        ],
    }


def microsoft_components(stage):
    """The Microsoft redistributable files deployed beside the Windows player."""
    components = []
    runtime = sorted(p.name for p in stage.glob("*.dll") if MSVC_RUNTIME.fullmatch(p.name))
    for name in MICROSOFT_FILES + tuple(runtime):
        found = sorted(stage.rglob(name))
        if len(found) > 1:
            raise Failure(f"expected at most one {name} in the package")
        for path in found:
            components.append({
                "type": "file" if name.endswith(".exe") else "library",
                "bom-ref": "microsoft:" + name,
                "name": path.relative_to(stage).as_posix(),
                "supplier": {"name": "Microsoft"},
                "description": "Microsoft redistributable deployed beside the player.",
                "licenses": [{"license": {
                    "name": "Microsoft redistribution terms of Visual Studio or the Windows SDK"
                }}],
                "hashes": [{"alg": "SHA-256", "content": sha256(path)}],
            })
    return components


def inventory_entry(path):
    entry = {"sha256": sha256(path), "size": path.stat().st_size}
    if not WINDOWS:
        entry["executable"] = bool(path.stat().st_mode & stat.S_IXUSR)
    return entry


def installed_files(directory):
    # glob/rglob can silently skip a directory on a scan error.
    with os.scandir(directory) as entries:
        paths = sorted(Path(entry.path) for entry in entries)
    for path in paths:
        attrs = path.lstat()
        if getattr(attrs, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            raise Failure(f"unexpected Windows link: {path}")
        if stat.S_ISDIR(attrs.st_mode):
            yield from installed_files(path)
        else:
            yield path, attrs.st_mode


def inventory(stage):
    """Include link targets as well as regular file digests."""
    files = {}
    for path, mode in installed_files(stage):
        name = path.relative_to(stage).as_posix()
        if stat.S_ISLNK(mode):
            target = os.readlink(path)
            if (
                WINDOWS
                or os.path.isabs(target)
                or not path.is_file()
                or not path.resolve().is_relative_to(stage)
            ):
                raise Failure(f"unexpected link {name} -> {target}")
            files[name] = {"link": target}
        elif stat.S_ISREG(mode):
            files[name] = inventory_entry(path)
        else:
            raise Failure(f"unexpected file type: {name}")
    return files


def require_runtime(stage):
    """Check the supported deployment layout before writing any metadata."""
    paths = [PLAYER, BIN + "qt.conf", "qml/QtQuick/Controls/Basic/qmldir"]
    if WINDOWS:
        paths += ["Qt6Core.dll", "Qt6Quick.dll", "plugins/platforms/qwindows.dll", *MSVC_REQUIRED]
    else:
        paths += ["lib/libQt6Core.so.6", "lib/libQt6Quick.so.6", "plugins/platforms/libqxcb.so"]
    for name in paths:
        path = stage / name
        if not path.is_file() or path.stat().st_size == 0:
            raise Failure(f"missing or empty runtime file: {name}")
    if not WINDOWS and not os.access(stage / PLAYER, os.X_OK):
        raise Failure(f"{PLAYER} is not executable")


def check_copy(entries, tree):
    found = inventory(tree)
    for path in sorted(entries.keys() | found.keys()):
        if found.get(path) != entries.get(path):
            raise Failure(f"archive mismatch: {path}")


def archive(stage, entries, out, epoch):
    """Preserve Qt's relative library links on Linux and package regular files on Windows."""
    if WINDOWS:
        stamp = datetime.datetime.fromtimestamp(epoch, datetime.timezone.utc).timetuple()[:6]
        with zipfile.ZipFile(out, "x") as archive:
            for name in sorted(entries):
                item = zipfile.ZipInfo(name, stamp)
                item.create_system = 3
                item.external_attr = 0o100644 << 16
                item.compress_type = zipfile.ZIP_DEFLATED
                archive.writestr(item, (stage / name).read_bytes())
    else:
        with out.open("xb") as raw, gzip.GzipFile(
            filename="", mode="wb", fileobj=raw, mtime=epoch, compresslevel=5
        ) as data:
            with tarfile.open(fileobj=data, mode="w|") as archive:
                for name, entry in sorted(entries.items()):
                    item = tarfile.TarInfo(name)
                    item.mtime = epoch
                    if "link" in entry:
                        item.type = tarfile.SYMTYPE
                        item.linkname = entry["link"]
                        item.mode = 0o777
                        archive.addfile(item)
                    else:
                        item.mode = 0o755 if entry["executable"] else 0o644
                        item.size = entry["size"]
                        with (stage / name).open("rb") as f:
                            archive.addfile(item, f)


def pack(work, info):
    stage = work / "stage"
    info["files"] = inventory(stage)
    require_runtime(stage)
    manifest = stage / "MANIFEST.json"
    with manifest.open("xb") as f:
        f.write((json.dumps(info, indent=2) + "\n").encode())
    entries = dict(info["files"])
    entries[manifest.name] = inventory_entry(manifest)
    suffix = ".zip" if WINDOWS else ".tar.gz"
    path = work / f"pinch64-qt-{info['commit'][:12]}-{TARGET}{suffix}"
    pending = work / ("pending" + suffix)
    archive(stage, entries, pending, info["source_date_epoch"])
    check = work / "unpacked"
    check.mkdir()
    subprocess.run(["cmake", "-E", "tar", "xf", pending], cwd=check, check=True)
    check_copy(entries, check)
    pending.rename(path)
    print(f"{sha256(path)}  {path.name}")
    print(f"{entries[PLAYER]['sha256']}  {PLAYER}")
    print(f"{len(entries)} entries checked against {info['commit']}")
    if info.get("missing_license_texts"):
        print("Missing license texts for " + ", ".join(info["missing_license_texts"]))
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path, required=True, help="native Qt SDK prefix")
    parser.add_argument("--out", type=Path, required=True, help="new directory for this entire build")
    parser.add_argument("--revision", default="HEAD", help="committed Pinch64 revision")
    parser.add_argument("--tests", action="store_true", help="also build the workflow test outside the package")
    parser.add_argument(
        "--qt-sources", type=Path,
        help="directory with the pinned Qt (and on Linux ICU) source archives, for"
        " the license texts and notices a public package needs",
    )
    parser.add_argument(
        "--source", action="store_true",
        help="also write the corresponding source archive, as libretro.py --source does",
    )
    parser.add_argument(
        "--verify", action="store_true",
        help="build the package again under another path and require identical bytes",
    )
    args = parser.parse_args()
    if not WINDOWS and not sys.platform.startswith("linux"):
        parser.error("use Linux or Windows x64")
    try:
        sdk, work = args.sdk.resolve(), args.out.resolve()
        qt_sources = args.qt_sources and args.qt_sources.resolve()
        info, env = build(REPO, args.revision, sdk, work, args.tests)
        notices(work, sdk, info, env, qt_sources)
        package = pack(work, info)
        if args.verify:
            # The same recipe under another directory, with the same CMake
            # options, which the manifest records.
            again, again_env = build(REPO, info["commit"], sdk, work / "verify", args.tests)
            notices(work / "verify", sdk, again, again_env, qt_sources)
            second = pack(work / "verify", again)
            if sha256(second) != sha256(package):
                raise Failure(f"a second build under {work / 'verify'} differs from {package.name}")
            print(f"verified: a second build under another path is byte-identical to {package.name}")
        if args.source:
            from libretro import write_source

            out, digest, _ = write_source(
                REPO, work / "src", env, info["commit"], info["parallel_rdp_export"],
                info["source_date_epoch"], work, work,
            )
            print(f"{digest}  {out.name}")
    except (Failure, OSError, subprocess.CalledProcessError) as e:
        print(f"qt.py: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
