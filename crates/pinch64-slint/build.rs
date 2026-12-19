// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    #[cfg(feature = "player")]
    {
        use slint_build::{CompilerConfiguration, EmbedResourcesKind};

        let config = CompilerConfiguration::new()
            .with_style("fluent".into())
            .embed_resources(EmbedResourcesKind::EmbedFiles);
        slint_build::compile_with_config(".", config).expect("compile the Pinch64 interface");
    }
}
