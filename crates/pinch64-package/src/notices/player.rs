// SPDX-License-Identifier: GPL-3.0-or-later
//! Slint licensing choices and resources absent from Cargo's linked edges.

use super::{Linked, Notices, Subject, collect, component, package, workspace};
use crate::{EXPORT, build::Build, inputs::sha256, stage::Stage};
use anyhow::{Result, ensure};
use pinch64_ci::WEB;
use serde_json::{Value, json};
use std::{fmt::Write, fs, path::Path};

pub(crate) const LICENSE: &str = "GPL-3.0-only";
const APACHE: &[&str] = &[
    "accesskit",
    "accesskit_atspi_common",
    "accesskit_consumer",
    "accesskit_unix",
    "accesskit_windows",
    "accesskit_winit",
    "lyon_algorithms",
    "lyon_extra",
    "lyon_geom",
    "lyon_path",
    "profiling",
    "spirv",
];
pub(crate) const SDL_TEXTS: &[&str] = &[
    "LICENSE.txt",
    "src/video/yuv2rgb/LICENSE",
    "src/hidapi/AUTHORS.txt",
    "src/hidapi/LICENSE.txt",
    "src/hidapi/LICENSE-gpl3.txt",
];
const CANTARELL: &str = "d15f25bcdaba2e25f54c32d4e29e68fedeb1b7a1d8fbc83f7c4475916e93b55f";
const CANTARELL_NOTICE: &str = "Copyright (c) 2009-2011, Understanding Limited (dave@understandinglimited.com),\nCopyright (c) 2010-2011, Jakub Steiner (jimmac@gmail.com).\n\n";

fn select(item: &mut Linked, supplements: &Path, apache: &Path, features: &Value) -> Result<()> {
    let name = item.name.as_str();
    let offers = |license: &str| item.license.split(" OR ").any(|s| s == license);
    if name == "slint" || name.starts_with("i-slint-") {
        ensure!(
            offers(LICENSE),
            "review Slint license for {name} {}",
            item.version
        );
        item.license = LICENSE.into();
        item.extra
            .push(item.directory.join(format!("LICENSES/{LICENSE}.txt")));
    } else if matches!(name, "clipboard-win" | "taffy") {
        let (version, license, file) = match name {
            "clipboard-win" => ("5.5.0", "BSL-1.0", "clipboard-win-BSL-1.0.txt"),
            _ => ("0.15.1", "MIT", "taffy-MIT.txt"),
        };
        ensure!(
            item.version == version && item.license == license,
            "review supplemental license for {name} {}",
            item.version
        );
        item.extra.push(supplements.join(file));
    } else if APACHE.contains(&name) || matches!(name, "const-field-offset" | "vtable") {
        ensure!(
            offers("Apache-2.0"),
            "review Apache-2.0 selection for {name} {}",
            item.version
        );
        item.license = "Apache-2.0".into();
        item.extra.push(if APACHE.contains(&name) {
            apache.to_owned()
        } else {
            item.directory.join("LICENSES/Apache-2.0.txt")
        });
    } else if name == "dpi"
        && features["dpi"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == "std"))
    {
        // std excludes the imported libm code. Still retain LICENSE-LIBM-MIT.
        ensure!(
            item.license == "Apache-2.0 AND MIT",
            "review dpi's std license"
        );
        item.license = "Apache-2.0".into();
    }
    Ok(())
}

fn slint_inputs() -> [Value; 2] {
    let flutter = "d6bed8ff6135cdd414f14edc3063f761d47ca846";
    let android = "android-15.0.0_r1";
    [
        json!({"type":"library","bom-ref":"native:flutter-scroll","name":"Flutter scroll simulations and velocity trackers",
            "version":flutter,"description":"Portions adapted in i-slint-core.",
            "copyright":"Copyright 2014 The Flutter Authors. All rights reserved.","licenses":[{"expression":"BSD-3-Clause"}],
            "externalReferences":[{"type":"vcs","url":format!("https://github.com/flutter/flutter/tree/{flutter}")}]}),
        json!({"type":"library","bom-ref":"native:android-spline","name":"Android OverScroller spline","version":android,
            "description":"Portable spline in i-slint-core.","copyright":"Copyright (C) 2010 The Android Open Source Project",
            "licenses":[{"expression":"Apache-2.0"}],"externalReferences":[{"type":"vcs",
            "url":format!("https://android.googlesource.com/platform/frameworks/base/+/{android}/core/java/android/widget/OverScroller.java")}]}),
    ]
}

fn linux(
    packages: &[Value],
    stage: &Stage,
    notices: &mut Notices,
    supplements: &Path,
) -> Result<()> {
    let font = package(packages, "sctk-adwaita")?
        .1
        .join("src/title/Cantarell-Regular.ttf");
    ensure!(
        sha256(&font)? == CANTARELL,
        "review Cantarell's copyright and license"
    );
    let mut license = CANTARELL_NOTICE.as_bytes().to_vec();
    license.extend(fs::read(supplements.join("OFL-1.1.txt"))?);
    stage.put("licenses/native/Cantarell-OFL-1.1.txt", license)?;
    notices.components.push(json!({"type":"file","bom-ref":"font:cantarell","name":"Cantarell Regular","version":"0.05",
        "copyright":CANTARELL_NOTICE.trim(),"description":"Wayland window title fallback embedded by sctk-adwaita.",
        "licenses":[{"expression":"OFL-1.1"}],"hashes":[{"alg":"SHA-256","content":CANTARELL}]}));
    for (name, source, file) in [
        (
            "rfd",
            "src/backend/xdg_desktop_portal/window_identifier/LICENSE",
            "portal-window-MIT.txt",
        ),
        (
            "wayland-protocols",
            "protocols/COPYING",
            "wayland-COPYING.txt",
        ),
        (
            "wayland-protocols-plasma",
            "plasma-wayland-protocols/COPYING.LIB",
            "plasma-COPYING.LIB",
        ),
    ] {
        stage.copy(
            &package(packages, name)?.1.join(source),
            &format!("licenses/native/{file}"),
        )?;
    }
    notices.rows.push_str(include_str!("linux.md.in"));
    Ok(())
}

pub(crate) fn write(
    build: &Build<'_>,
    stage: &Stage,
    info: &Value,
    packages: &[Value],
    linked: &mut [Linked],
    microsoft: Vec<Value>,
) -> Result<()> {
    workspace(build, stage, "LICENSE")?;
    stage.copy(&build.source.join("tools/package/PLAYER.md"), "PLAYER.md")?;
    let supplements = build.source.join("tools/package/licenses");
    let (slint, compiler) = package(packages, "i-slint-compiler")?;
    ensure!(
        info["slint"] == slint && package(packages, "slint-build")?.0 == slint,
        "check Slint runtime and compiler versions"
    );
    let apache = compiler.join("LICENSES/Apache-2.0.txt");
    for item in &mut *linked {
        select(item, &supplements, &apache, &info["features"])?;
    }
    let mut notices = collect(build, stage, linked)?;
    notices.components.extend(slint_inputs());
    let (sdl, root) = package(packages, "sdl3-src")?;
    for file in SDL_TEXTS {
        stage.copy(
            &root.join("SDL").join(file),
            &format!("licenses/SDL/{file}"),
        )?;
    }
    for file in ["Fluent-MIT.txt", "Flutter-BSD-3-Clause.txt"] {
        stage.copy(&supplements.join(file), &format!("licenses/native/{file}"))?;
    }
    for (name, crate_name, version, license, description) in [
        (
            "SDL",
            "sdl3-src",
            sdl,
            "Zlib AND BSD-3-Clause AND GPL-3.0-only",
            "Statically linked SDL 3 with yuv2rgb and HIDAPI.",
        ),
        (
            "Slint Fluent widgets",
            "i-slint-compiler",
            slint,
            "GPL-3.0-only AND MIT",
            "Compiled widget resources including Microsoft Fluent UI System Icons.",
        ),
    ] {
        let mut item = component(&notices.checksums, crate_name, version, license)?;
        item["name"] = json!(name);
        item["description"] = json!(description);
        notices.components.push(item);
    }
    notices.rows = format!(
        include_str!("player.md.in"),
        web = WEB,
        commit = build.revision.commit,
        export = EXPORT,
        renderer = build.revision.renderer,
        table = notices.rows,
        sdl = sdl,
        slint = slint
    );
    if linked.iter().any(|item| item.name == "option-ext") {
        let (version, _) = package(packages, "option-ext")?;
        writeln!(
            notices.rows,
            "Unmodified option-ext source is available under MPL-2.0 in vendor/option-ext-{version}/ and from https://crates.io/api/v1/crates/option-ext/{version}/download"
        )?;
    }
    if microsoft.is_empty() {
        linux(packages, stage, &mut notices, &supplements)?;
    } else {
        notices.components.extend(microsoft);
        writeln!(
            notices.rows,
            "\nThis package includes Microsoft Visual C++ redistributable DLLs under Visual Studio redistribution terms. MANIFEST.json records the runtime version, hashes and direct imports."
        )?;
    }
    stage.put("THIRD_PARTY.md", &notices.rows)?;
    notices.write_sbom(
        stage,
        build.revision,
        Subject {
            name: "Pinch64 player",
            file: build.platform.player_file(),
            kind: "application",
            license: LICENSE,
        },
    )
}

#[test]
fn supplemental_and_selected_licenses_are_bound_to_the_reviewed_inputs() -> Result<()> {
    let dir = Path::new("crate");
    let mut item = Linked {
        name: "slint".into(),
        version: "1.19.1".into(),
        license: "MIT".into(),
        directory: dir.into(),
        local: false,
        extra: Vec::new(),
    };
    assert!(select(&mut item, dir, dir, &Value::Null).is_err());
    item.license = format!("MIT OR {LICENSE}");
    select(&mut item, dir, dir, &Value::Null)?;
    assert_eq!(item.license, LICENSE);
    assert_eq!(item.extra, [dir.join("LICENSES/GPL-3.0-only.txt")]);
    item.name = "clipboard-win".into();
    item.license = "BSL-1.0".into();
    assert!(select(&mut item, dir, dir, &Value::Null).is_err());
    item.name = "dpi".into();
    item.license = "Apache-2.0 AND MIT".into();
    select(&mut item, dir, dir, &json!({"dpi":["std"]}))?;
    assert_eq!(item.license, "Apache-2.0");
    Ok(())
}
