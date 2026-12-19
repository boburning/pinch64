// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    println!("cargo::rustc-check-cfg=cfg(slint_inspection)");
    #[cfg(feature = "player")]
    {
        use slint_build::{CompilerConfiguration, EmbedResourcesKind};

        let config = CompilerConfiguration::new()
            .with_style("fluent".into())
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
