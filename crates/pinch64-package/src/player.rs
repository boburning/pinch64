// SPDX-License-Identifier: GPL-3.0-or-later
//! Native desktop player recipe. Build and archive the production executable
//! before enabling inspection for the generated UI and service tests.

use crate::{
    build::{Artifacts, Build, BuildArgs, registry_dir},
    check,
    inputs::sha256,
    notices::{
        self, package,
        player::{LICENSE, SDL_TEXTS},
    },
    platform::{PLAYER, Platform},
    release::version_numbers,
    runtime::{self, desktop},
    stage::Stage,
    training,
};
use anyhow::{Context, Result, ensure};
use pinch64_ci::valid_sha;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

const PACKAGE: &[&str] = &[
    "-p",
    "pinch64-slint",
    "--no-default-features",
    "--features",
    "player",
];
const NATIVE: &[&str] = &["sdl3-src", "sdl3-sys", "aws-lc-sys"];

#[derive(clap::Args)]
pub struct Player {
    #[command(flatten)]
    build: BuildArgs,
    /// Run the service and compiled UI tests after staging production.
    #[arg(long)]
    tests: bool,
}

const REQUIRED: &[(&str, &[&str])] = &[
    ("pinch64-slint", &["player"]),
    ("pinch64-player", &[]),
    (
        "pinch64-host",
        &["native-rsp", "compiled-cpu", "rdp", "archive-content"],
    ),
    ("pinch64-core", &["native-rsp", "compiled-cpu"]),
    (
        "slint",
        &[
            "backend-winit",
            "renderer-femtovg-wgpu",
            "renderer-software",
            "accessibility",
        ],
    ),
    ("i-slint-backend-winit", &[]),
    ("sdl3", &["build-from-source-static"]),
    ("sdl3-sys", &["link-static"]),
    ("dpi", &["std"]),
    ("rfd", &[]),
];

fn features(nodes: BTreeMap<String, BTreeSet<String>>) -> Result<Value> {
    let mut selected = BTreeMap::new();
    for &(package, required) in REQUIRED {
        let features = nodes
            .get(package)
            .with_context(|| format!("missing player dependency {package}"))?;
        ensure!(
            required.iter().all(|f| features.contains(*f)),
            "missing player feature for {package}"
        );
        selected.insert(package, features);
    }
    for name in [
        "i-slint-backend-qt",
        "i-slint-backend-linuxkms",
        "i-slint-renderer-skia",
        "i-slint-backend-testing",
        "slint-interpreter",
        "i-slint-live-preview",
    ] {
        ensure!(
            !nodes.contains_key(name),
            "unexpected backend or development dependency {name}"
        );
    }
    ensure!(
        ["backend-qt", "live-preview", "mcp"]
            .iter()
            .all(|s| !nodes["slint"].contains(*s)),
        "unexpected Slint features"
    );
    Ok(serde_json::to_value(selected)?)
}

// Shared by staging and archive/AppImage readback. No unlisted DLLs or
// development files may accompany an otherwise valid player.
pub(crate) fn validate(info: &Value, platform: Platform, files: &Value) -> Result<()> {
    let binary = platform.player_file();
    ensure!(
        info["format"] == PLAYER
            && info["target"] == platform.target()
            && info["player"] == binary
            && info["commit"].as_str().is_some_and(valid_sha),
        "unexpected player identity"
    );
    ensure!(
        // Packages from before the compiled CPU functions say "reference".
        (info["cpu"] == "native" || info["cpu"] == "reference")
            && info["native_rsp_default"] == true,
        "incorrect player engines"
    );
    let slint = info["slint"].as_str().context("missing Slint version")?;
    ensure!(
        version_numbers(slint).is_some()
            && info["license"] == LICENSE
            && info["missing_license_texts"] == json!([]),
        "invalid Slint version, license or license result"
    );
    ensure!(
        &info["files"] == files,
        "archive contents differ from player manifest"
    );
    let mut required = vec![
        "LICENSE",
        "COPYING.md",
        "THIRD_PARTY.md",
        "PLAYER.md",
        "SBOM.cdx.json",
        binary,
        "licenses/rust-std/COPYRIGHT-library.html",
        "licenses/native/Fluent-MIT.txt",
        "licenses/native/apache-2.0.txt",
        "licenses/native/Flutter-BSD-3-Clause.txt",
        "licenses/option-ext-0.2.0/LICENSE.txt",
        "licenses/taffy-0.15.1/taffy-MIT.txt",
    ];
    if platform == Platform::Windows {
        required.extend(desktop::REQUIRED);
        required.push("licenses/clipboard-win-5.5.0/clipboard-win-BSL-1.0.txt");
    } else {
        required.push("licenses/native/Cantarell-OFL-1.1.txt");
        ensure!(
            files[binary]["executable"] == true,
            "Linux player must be executable"
        );
    }
    let mut all = required.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    all.extend(SDL_TEXTS.iter().map(|s| format!("licenses/SDL/{s}")));
    all.push(format!("licenses/slint-{slint}/{LICENSE}.txt"));
    for file in all {
        ensure!(
            !files[&file].is_null(),
            "missing required player file {file}"
        );
    }
    for (name, item) in files.as_object().context("invalid player inventory")? {
        ensure!(
            item["size"].as_u64().is_some_and(|n| n > 0),
            "empty player file {name}"
        );
        ensure!(
            name.starts_with("licenses/")
                || required.contains(&name.as_str())
                || platform == Platform::Windows && desktop::crt_dll(name),
            "unexpected package file {name}"
        );
    }
    Ok(())
}

const TESTS: &[&str] = &[
    "surface_tests::desktop_controls_on_the_semantic_backend",
    "app::room::tests::closing_a_room_waits_for_a_save_or_confirmation",
    "player::progress_tests::keyboard_changes_need_home_or_a_paused_game",
    "player::tests::save_recommendation_does_not_mount_a_shared_profile_card",
    "progress::tests::card_recovery::numbered_restore_keeps_its_slot_and_cold_loads_the_selected_raw_card",
    "progress::tests::card_import_refuses_cartridge_progress_with_the_same_capacity",
];

fn test_candidate(build: &Build<'_>) -> Result<()> {
    let mut command = build.command("cargo");
    command
        .args(["test", "--locked", "--release"])
        .args(PACKAGE)
        .args([
            "-p",
            "pinch64-player",
            "--lib",
            "--bins",
            "--",
            "--format",
            "pretty",
            "--color",
            "never",
        ])
        .env("SLINT_EMIT_DEBUG_INFO", "1")
        .env("SDL_AUDIO_DRIVER", "dummy");
    pinch64_ci::passed(command, TESTS)
}

fn packages(build: &Build<'_>) -> Result<Vec<Value>> {
    build.metadata(&[
        "--filter-platform",
        build.platform.target(),
        "--features",
        "pinch64-slint/player",
    ])
}

impl Player {
    pub fn run(self) -> Result<()> {
        self.build.produce(true, |build, _, first| {
            produce(build, self.build.pgo, self.tests && first)
        })
    }
}

pub(super) fn graph() -> Vec<&'static str> {
    [&["build", "--locked", "--release"], PACKAGE].concat()
}

fn produce(build: &mut Build<'_>, pgo: bool, tests: bool) -> Result<Artifacts> {
    let platform = build.platform;
    let revision = build.revision;
    let packages = packages(build)?;
    let roots = desktop::maps(build, &packages, "sdl3-src", NATIVE)?;
    let selected = features(training::features(build, PACKAGE)?)?;
    let mut linked = notices::linked(build, &packages, PACKAGE, false)?;
    let slint = package(&packages, "slint")?.0;
    ensure!(
        linked
            .iter()
            .all(|item| !item.name.starts_with("i-slint-") || item.version == slint),
        "mismatched Slint component versions"
    );
    let mut args = graph();
    let profile = if pgo {
        Some(training::train(build, &args)?)
    } else {
        None
    };
    args.extend(["--bin", "pinch64"]);
    // Native builds without --target apply remaps to proc macros too.
    check(build.command("cargo").args(&args))?;
    let filename = platform.player_file();
    let binary = build
        .target
        .join("release")
        .join(filename.rsplit('/').next().unwrap());
    let image = fs::read(&binary)?;
    desktop::check_paths(&image, platform, &roots)?;
    let recipe = json!({
        "crates/pinch64-package/src":env!("PINCH64_PACKAGER_SRC"),
        "crates/pinch64-package/build.rs":env!("PINCH64_PACKAGER_BUILD"),
        "crates/pinch64-package/Cargo.toml":env!("PINCH64_PACKAGER_MANIFEST"),
        "PLAYER.md":sha256(&build.source.join("tools/package/PLAYER.md"))?
    });
    let mut info = json!({"format":PLAYER,"commit":revision.commit,"parallel_rdp_export":revision.renderer,
        "source_date_epoch":revision.epoch,"recipe_sha256":recipe,"target":platform.target(),"player":filename,
        "license":LICENSE,"cpu":"native","native_rsp_default":true,"features":selected,"slint":slint,
        "cargo_command":training::describe(&args),"rustc":build.version("rustc")?,"cargo":build.version("cargo")?,
        "cmake":build.version("cmake")?,"packager":concat!("pinch64-package ",env!("CARGO_PKG_VERSION")),
        "compression":"flate2/zlib-rs","runtime_floor":runtime::floor(platform,&binary)?});
    if let Some(profile) = profile {
        info["profile_guided"] = profile;
    }
    let stage = Stage::new(build.work.join("stage"))?;
    stage.put(filename, image)?;
    let binary_sha = sha256(&stage.path.join(filename))?;
    let mapping = "rustc roots remapped to /pinch64, /target, /cargo and /vendor";
    let microsoft = match platform {
        Platform::Windows => {
            info["ninja"] = json!(build.version("ninja")?);
            info["ldflags"] = json!("/Brepro /DEBUG:NONE");
            info["source_paths"] =
                json!(format!("{mapping}, native paths trimmed by cl /d1trimfile"));
            desktop::install(&stage, &mut info)?
        }
        Platform::Linux => {
            stage.executable(filename)?;
            info["cc"] = json!(build.version("cc")?);
            info["cxx"] = json!(build.version("c++")?);
            info["source_paths"] = json!(format!(
                "{mapping}, native paths mapped with -ffile-prefix-map"
            ));
            Vec::new()
        }
    };
    desktop::imports(&stage, platform, &info["runtime_floor"])?;
    notices::player::write(build, &stage, &info, &packages, &mut linked, microsoft)?;
    info["missing_license_texts"] = json!([]);
    info["files"] = stage.inventory()?;
    validate(&info, platform, &info["files"])?;
    stage.manifest(&info)?;
    let path = build
        .work
        .join(platform.player_name(&revision.commit[..12]));
    stage.pack_player(&path, revision.epoch)?;
    if tests {
        test_candidate(build)?;
    }
    Ok(Artifacts {
        files: vec![path],
        binary_sha,
        registry: registry_dir(&packages)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_identifies_the_executing_recipe() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            env!("PINCH64_PACKAGER_SRC"),
            crate::inputs::source_tree_sha256(&root.join("src"))?
        );
        assert_eq!(
            env!("PINCH64_PACKAGER_MANIFEST"),
            sha256(&root.join("Cargo.toml"))?
        );
        assert_eq!(
            env!("PINCH64_PACKAGER_BUILD"),
            sha256(&root.join("build.rs"))?
        );
        Ok(())
    }
    #[test]
    fn production_ui_requires_the_generated_player_and_excludes_development_backends() -> Result<()>
    {
        let mut nodes = BTreeMap::new();
        for &(name, features) in REQUIRED {
            nodes.insert(
                name.to_owned(),
                features
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<BTreeSet<_>>(),
            );
        }
        features(nodes.clone())?;
        nodes.insert("i-slint-backend-qt".into(), BTreeSet::new());
        assert!(features(nodes.clone()).is_err());
        nodes.remove("i-slint-backend-qt");
        for engine in ["native-rsp", "compiled-cpu"] {
            let mut nodes = nodes.clone();
            nodes.get_mut("pinch64-host").unwrap().remove(engine);
            assert!(features(nodes).is_err(), "{engine}");
        }
        Ok(())
    }

    #[test]
    fn required_tests_cannot_disappear_or_be_ignored() -> Result<()> {
        let mut report = pinch64_ci::libtest::Results::default();
        report.line("test result: ok. 1 passed; 0 failed; 1 ignored");
        for case in &TESTS[1..] {
            report.line(&format!("test {case} ... ok"));
        }
        report.line(&format!("test {} ... ignored", TESTS[0]));
        assert!(report.require(TESTS).is_err());
        report.line(&format!("test {} ... ok", TESTS[0]));
        report.require(TESTS)?;
        report.line(&format!("test {} ... ok", TESTS[0]));
        assert!(report.require(TESTS).is_err());
        Ok(())
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires the initialized renderer and locked crate cache"]
    fn committed_player_graph_and_license_inventory() -> Result<()> {
        use crate::{
            build::{new_work, repo},
            source::Revision,
        };
        let revision = Revision::resolve(&repo()?, "HEAD")?;
        let (_tmp, work) = new_work("p64-graph-")?;
        revision.export(&work.join("src"))?;
        let mut build = Build::new(&revision, &work, false, true)?;
        let packages = packages(&build)?;
        desktop::maps(&mut build, &packages, "sdl3-src", NATIVE)?;
        let features = features(training::features(&build, PACKAGE)?)?;
        let mut linked = notices::linked(&build, &packages, PACKAGE, false)?;
        let stage = Stage::new(work.join("stage"))?;
        stage.put("bin/pinch64", "fixture")?;
        stage.executable("bin/pinch64")?;
        let mut info = json!({"slint":package(&packages,"slint")?.0,"features":features,"target":build.platform.target(),
            "format":PLAYER,"player":"bin/pinch64","license":LICENSE,"cpu":"native","native_rsp_default":true,
            "commit":revision.commit,"missing_license_texts":[]});
        notices::player::write(&build, &stage, &info, &packages, &mut linked, Vec::new())?;
        info["files"] = stage.inventory()?;
        validate(&info, build.platform, &info["files"])?;
        stage.manifest(&info)?;
        stage.pack_player(&work.join("player.tar.gz"), revision.epoch)?;
        let sbom: Value = serde_json::from_slice(&fs::read(stage.path.join("SBOM.cdx.json"))?)?;
        ensure!(
            sbom["components"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["bom-ref"] == "patched:rfd@0.18.0")
        );
        Ok(())
    }
}
