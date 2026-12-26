# SPDX-License-Identifier: GPL-3.0-or-later
"""License selections and additional components in the standalone player."""

import hashlib
from pathlib import Path

from package_inputs import Failure, collect, cyclonedx, lock_checksums, native_components

PLAYER_LICENSE = "GPL-3.0-only"
# These crates offer Apache-2.0 but omit its text from the crate archive.
APACHE_CRATES = {
    "accesskit", "accesskit_atspi_common", "accesskit_consumer", "accesskit_unix",
    "accesskit_windows", "accesskit_winit", "lyon_algorithms", "lyon_extra",
    "lyon_geom", "lyon_path", "profiling", "spirv",
}
# See licenses/NOTICES.txt for the upstream revisions and asset provenance.
SUPPLEMENTS = {
    "clipboard-win": ("5.5.0", "BSL-1.0", "clipboard-win-BSL-1.0.txt"),
    "taffy": ("0.15.1", "MIT", "taffy-MIT.txt"),
}
CANTARELL_SHA256 = "d15f25bcdaba2e25f54c32d4e29e68fedeb1b7a1d8fbc83f7c4475916e93b55f"
CANTARELL_NOTICE = """\
Copyright (c) 2009-2011, Understanding Limited (dave@understandinglimited.com),
Copyright (c) 2010-2011, Jakub Steiner (jimmac@gmail.com).

"""
SDL_TEXTS = (
    "LICENSE.txt",
    "src/video/yuv2rgb/LICENSE",
    "src/hidapi/AUTHORS.txt",
    "src/hidapi/LICENSE.txt",
    "src/hidapi/LICENSE-gpl3.txt",
)


def package(packages, name):
    found = [p for p in packages if p["name"] == name]
    if len(found) != 1:
        raise Failure(f"expected exactly one version of {name}")
    return found[0]["version"], Path(found[0]["manifest_path"]).parent


def select_licenses(linked, supplements, apache, features):
    """Keep declared expressions unless we select a specific option or feature."""
    selected, texts = [], {}
    for key, (declared, directory, local) in linked:
        name, version = key
        license_ = declared
        if name == "slint" or name.startswith("i-slint-"):
            if PLAYER_LICENSE not in declared.split(" OR "):
                raise Failure(f"review the Slint license for {name} {version}")
            license_ = PLAYER_LICENSE
            texts[name] = [directory / f"LICENSES/{PLAYER_LICENSE}.txt"]
        elif name in SUPPLEMENTS:
            expected, license_, filename = SUPPLEMENTS[name]
            if (version, declared) != (expected, license_):
                raise Failure(f"review the supplemental license for {name} {version}")
            texts[name] = [supplements / filename]
        elif name in APACHE_CRATES or name in ("const-field-offset", "vtable"):
            if "Apache-2.0" not in declared.split(" OR "):
                raise Failure(f"review Apache-2.0 selection for {name} {version}")
            license_ = "Apache-2.0"
            texts[name] = [
                directory / "LICENSES/Apache-2.0.txt"
                if name in ("const-field-offset", "vtable") else apache
            ]
        elif name == "dpi" and "std" in features[name]:
            # dpi's README and src/lib.rs expressly remove the imported libm
            # code with std. Retain its distributed LICENSE-LIBM-MIT as well.
            if declared != "Apache-2.0 AND MIT":
                raise Failure("review dpi's std license")
            license_ = "Apache-2.0"
        selected.append((key, (license_, directory, local)))
    return selected, texts


def crate_component(name, crate, version, license_, description, checksums):
    """A non-Rust input compiled into the player from a build dependency."""
    purl = f"pkg:cargo/{crate}@{version.replace('+', '%2B')}"
    return {
        "type": "library",
        "bom-ref": purl,
        "name": name,
        "version": version,
        "purl": purl,
        "description": description,
        "licenses": [{"expression": license_}],
        "hashes": [{"alg": "SHA-256", "content": checksums[(crate, version)]}],
    }


def slint_components():
    """Original inputs cited by i-slint-core's scroll and velocity code."""
    flutter = "d6bed8ff6135cdd414f14edc3063f761d47ca846"
    android = "android-15.0.0_r1"
    return [
        {
            "type": "library",
            "bom-ref": "native:flutter-scroll",
            "name": "Flutter scroll simulations and velocity trackers",
            "version": flutter,
            "description": "Portions adapted in i-slint-core.",
            "copyright": "Copyright 2014 The Flutter Authors. All rights reserved.",
            "licenses": [{"expression": "BSD-3-Clause"}],
            "externalReferences": [
                {"type": "vcs", "url": f"https://github.com/flutter/flutter/tree/{flutter}"}
            ],
        },
        {
            "type": "library",
            "bom-ref": "native:android-spline",
            "name": "Android OverScroller spline",
            "version": android,
            "description": "Portable spline in i-slint-core.",
            "copyright": "Copyright (C) 2010 The Android Open Source Project",
            "licenses": [{"expression": "Apache-2.0"}],
            "externalReferences": [{
                "type": "vcs",
                "url": f"https://android.googlesource.com/platform/frameworks/base/+/{android}"
                "/core/java/android/widget/OverScroller.java",
            }],
        },
    ]


def core_notices(source, put):
    """Retain the actual permission notices from code in workspace crates."""
    for crate, name in (
        ("pinch64-core", "ipl2_checksum"),
        ("pinch64-core", "rsp_divider"),
        ("pinch64-core", "save_boards"),
        ("pinch64-host", "rumble_games"),
    ):
        file = source / f"crates/{crate}/src/{name}.rs"
        header = []
        for line in file.read_text(encoding="utf-8").splitlines():
            if line and (not line.startswith("//") or line.startswith("//!")):
                break
            header.append(line.removeprefix("//").removeprefix(" "))
        notice = "\n".join(header).strip() + "\n"
        if "Copyright" not in notice or "Permission" not in notice:
            raise Failure(f"review the third-party notice in {file.name}")
        put(f"licenses/{crate}/{name}.txt", notice.encode())


def linux_notices(packages, supplements, components, rows, put):
    _, adwaita = package(packages, "sctk-adwaita")
    font = adwaita / "src/title/Cantarell-Regular.ttf"
    if hashlib.sha256(font.read_bytes()).hexdigest() != CANTARELL_SHA256:
        raise Failure("review Cantarell's copyright and license")
    put("licenses/native/Cantarell-OFL-1.1.txt",
        CANTARELL_NOTICE.encode() + (supplements / "OFL-1.1.txt").read_bytes())
    components.append({
        "type": "file",
        "bom-ref": "font:cantarell",
        "name": "Cantarell Regular",
        "version": "0.05",
        "copyright": CANTARELL_NOTICE.strip(),
        "description": "Wayland window title fallback embedded by sctk-adwaita.",
        "licenses": [{"expression": "OFL-1.1"}],
        "hashes": [{"alg": "SHA-256", "content": CANTARELL_SHA256}],
    })
    _, rfd = package(packages, "rfd")
    put("licenses/native/portal-window-MIT.txt",
        (rfd / "src/backend/xdg_desktop_portal/window_identifier/LICENSE").read_bytes())
    _, protocols = package(packages, "wayland-protocols")
    put("licenses/native/wayland-COPYING.txt", (protocols / "protocols/COPYING").read_bytes())
    _, plasma = package(packages, "wayland-protocols-plasma")
    # Winit uses the bindings generated from the KWin blur protocol.
    plasma /= "plasma-wayland-protocols"
    put("licenses/native/plasma-COPYING.LIB", (plasma / "COPYING.LIB").read_bytes())
    rows += [
        "",
        "The Linux build applies the PulseAudio and PipeWire patches in crates/pinch64-sdl.",
        "The Linux desktop supplies system and driver libraries. See PLAYER.md and",
        "runtime_floor in MANIFEST.json for requirements and direct imports.",
        "",
        "- sctk-adwaita embeds Cantarell Regular 0.05 under OFL-1.1",
        "  (licenses/native/Cantarell-OFL-1.1.txt).",
        "- The rfd desktop portal window identifier carries its own MIT notice",
        "  (licenses/native/portal-window-MIT.txt).",
        "- Wayland protocol notices are in licenses/native/wayland-COPYING.txt.",
        "  Winit uses bindings generated from KDE's blur.xml, Copyright 2015",
        "  Martin Gräßlin and Marco Martin, LGPL-2.1-or-later",
        "  (licenses/native/plasma-COPYING.LIB). The source archive includes the",
        "  XML with wayland-protocols-plasma and the Rust binding generator.",
    ]


def notices(source, env, info, packages, linked, microsoft, player_sha256, put):
    commit = info["commit"]
    project = f"https://github.com/boburning/pinch64/blob/{commit}"
    put("LICENSE", (source / "LICENSE").read_bytes())
    copying = (source / "COPYING.md").read_bytes()
    for folder in ("docs", "site"):
        copying = copying.replace(f"]({folder}/".encode(), f"]({project}/{folder}/".encode())
    put("COPYING.md", copying)
    put("PLAYER.md", (source / "tools/package/PLAYER.md").read_bytes())
    core_notices(source, put)

    supplements = source / "tools/package/licenses"
    slint, compiler = package(packages, "i-slint-compiler")
    if slint != info["slint"] or package(packages, "slint-build")[0] != slint:
        raise Failure("check Slint runtime and compiler versions")
    linked, texts = select_licenses(
        linked, supplements, compiler / "LICENSES/Apache-2.0.txt", info["features"]
    )
    checksums = lock_checksums((source / "Cargo.lock").read_text(encoding="utf-8"))
    for key, (_, _, local) in linked:
        if not local and key not in checksums:
            raise Failure(f"missing Cargo.lock checksum for {key[0]} {key[1]}")
    rows = [
        "# Pinch64 player",
        "",
        "Original Pinch64 source remains GPL-3.0-or-later (COPYING.md).",
        "This combined player uses Slint under GPL-3.0-only and is distributed",
        "under GPL-3.0-only (LICENSE). Third-party components retain their terms.",
        "Pinch64 desktop artwork rights are reserved. See COPYING.md for scope.",
        f"Source https://github.com/boburning/pinch64/tree/{commit}",
        f"Renderer https://github.com/Themaister/parallel-rdp-standalone/tree/{info['parallel_rdp_export']}",
        "",
        "The table records linked components and selected licenses. Cargo.toml in",
        "each vendored crate records the full upstream expression. The dpi std",
        "feature uses Apache-2.0 and excludes the optional libm code.",
        "",
        "| Component | Version | License | Texts |",
        "| --- | --- | --- | --- |",
    ]
    module = info["parallel_rdp_export"]
    missing, rustc = collect(source, env, module, linked, rows, put, extra_texts=texts)
    if missing:
        raise Failure("missing license texts for " + ", ".join(missing))
    info["missing_license_texts"] = missing
    components = native_components(source, module) + slint_components()
    sdl, directory = package(packages, "sdl3-src")
    for name in SDL_TEXTS:
        put("licenses/SDL/" + name, (directory / "SDL" / name).read_bytes())
    components.append(crate_component(
        "SDL", "sdl3-src", sdl, "Zlib AND BSD-3-Clause AND GPL-3.0-only",
        "Statically linked SDL 3 with yuv2rgb and HIDAPI.", checksums,
    ))
    put("licenses/native/Fluent-MIT.txt", (supplements / "Fluent-MIT.txt").read_bytes())
    put("licenses/native/Flutter-BSD-3-Clause.txt",
        (supplements / "Flutter-BSD-3-Clause.txt").read_bytes())
    components.append(crate_component(
        "Slint Fluent widgets", "i-slint-compiler", slint, "GPL-3.0-only AND MIT",
        "Compiled widget resources including Microsoft Fluent UI System Icons.", checksums,
    ))
    rows += [
        f"| SDL | {sdl} | Zlib, yuv2rgb BSD-3-Clause, HIDAPI GPL-3.0-only | licenses/SDL/ |",
        f"| Slint Fluent widgets | {slint} | GPL-3.0-only, icons MIT | "
        "LICENSE, licenses/native/Fluent-MIT.txt |",
        "",
        "Slint is copyright © SixtyFPS GmbH and contributors, including",
        "Klarälvdalens Datakonsult AB. Its Fluent SVGs are copyright © Microsoft",
        "Corporation. Its scroll simulations and velocity trackers incorporate",
        "Flutter code under BSD-3-Clause (licenses/native/Flutter-BSD-3-Clause.txt).",
        "The Android spline includes code from OverScroller.java, Copyright (C)",
        "2010 The Android Open Source Project (licenses/native/apache-2.0.txt).",
        "",
        "The renderer patches are in crates/pinch64-rdp/native. The shader bank",
        "record and patches, including the SPIRV-Tools optimizer patch, are in",
        "crates/pinch64-rdp/generated. The ares ISC and PifChecksum MIT notices",
        "are in licenses/pinch64-core/ and licenses/pinch64-host/.",
        "",
        "The release's corresponding source archive includes the pinned renderer",
        "and crates.io sources under vendor/ at the versions in Cargo.lock.",
    ]
    if any(name == "option-ext" for (name, _), _ in linked):
        option, _ = package(packages, "option-ext")
        rows += [
            "Unmodified option-ext source is available under MPL-2.0 in",
            f"vendor/option-ext-{option}/ and from",
            f"https://crates.io/api/v1/crates/option-ext/{option}/download",
        ]
    if microsoft:
        components += microsoft
        rows += [
            "",
            "This package includes the Microsoft Visual C++ redistributable DLLs",
            "under Visual Studio redistribution terms. MANIFEST.json records",
            "the runtime version, hashes and direct imports.",
        ]
    else:
        linux_notices(packages, supplements, components, rows, put)
    put("THIRD_PARTY.md", ("\n".join(rows) + "\n").encode())
    put("SBOM.cdx.json", cyclonedx(
        "Pinch64 player", commit, info["player"], player_sha256, linked,
        checksums, components, rustc, info["source_date_epoch"],
        kind="application", subject_license=PLAYER_LICENSE,
    ))
