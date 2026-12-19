// SPDX-License-Identifier: GPL-3.0-or-later

#[cfg(feature = "player")]
#[path = "build/pseudolocale.rs"]
mod pseudolocale;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(slint_inspection)");
    #[cfg(feature = "player")]
    {
        use slint_build::{CompilerConfiguration, EmbedResourcesKind};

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
