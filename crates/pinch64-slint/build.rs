// SPDX-License-Identifier: GPL-3.0-or-later

#[cfg(feature = "player")]
#[path = "build/pseudolocale.rs"]
mod pseudolocale;

// Slint sets the running window icon. Explorer reads the executable resource.
#[cfg(feature = "player")]
fn windows_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    println!("cargo::rerun-if-changed=build/icon.rc");
    println!("cargo::rerun-if-changed=ui/brand/pinch64.ico");
    let resource = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("icon.res");
    // Plain Cargo sessions may have the SDK installed without a developer prompt.
    let compiler =
        find_msvc_tools::find_windows_sdk(&std::env::var("CARGO_CFG_TARGET_ARCH").unwrap())
            .and_then(|sdk| {
                sdk.path()
                    .map(|dir| dir.join("rc.exe"))
                    .find(|rc| rc.is_file())
            })
            .unwrap_or_else(|| "rc.exe".into());
    let status = std::process::Command::new(compiler)
        .args(["/nologo", "/fo"])
        .arg(&resource)
        .arg("build/icon.rc")
        .status()
        .expect("run Windows SDK rc.exe from the Visual Studio developer prompt");
    assert!(status.success(), "compile the Pinch64 executable icon");
    println!("cargo::rustc-link-arg-bin=pinch64={}", resource.display());
}

fn main() {
    println!("cargo::rustc-check-cfg=cfg(slint_inspection)");
    #[cfg(feature = "player")]
    {
        use slint_build::{CompilerConfiguration, EmbedResourcesKind};

        windows_icon();

        // Slint provides no runtime version string. Use the one resolved
        // version in the build, and stop on an ambiguous dependency graph.
        let lock = include_str!("../../Cargo.lock")
            .parse::<toml::Table>()
            .unwrap();
        let mut versions = lock["package"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"].as_str() == Some("slint"))
            .map(|p| p["version"].as_str().unwrap());
        let version = versions.next().expect("locked Slint dependency");
        assert!(versions.next().is_none(), "multiple Slint versions");
        println!("cargo::rustc-env=PINCH64_SLINT_VERSION={version}");

        let config = CompilerConfiguration::new()
            .with_style("fluent".into())
            .with_bundled_translations(pseudolocale::catalog())
            .embed_resources(EmbedResourcesKind::EmbedFiles);
        // ElementHandle needs compiler metadata even when Rust debug
        // symbols are stripped. Keep that metadata out of release players.
        let inspect = std::env::var("PROFILE").as_deref() == Ok("debug")
            || std::env::var("SLINT_EMIT_DEBUG_INFO").as_deref() == Ok("1");
        if inspect {
            println!("cargo::rustc-cfg=slint_inspection");
        }
        let config = config.with_debug_info(inspect);
        slint_build::compile_with_config(".", config).expect("compile the Pinch64 interface");
    }
}
