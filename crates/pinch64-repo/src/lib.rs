// SPDX-License-Identifier: GPL-3.0-or-later

//! Inputs shared by developer checks. Gradle owns Android versions.

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidVersions {
    pub compile_sdk: String,
    pub build_tools: String,
    pub ndk: String,
}

/// Use Gradle's catalog directly. User and command-line Gradle properties
/// must not silently change the toolchain behind the APK inspector.
pub fn android_versions() -> Result<AndroidVersions> {
    #[derive(Deserialize)]
    struct Catalog {
        versions: AndroidVersions,
    }

    let catalog: Catalog =
        toml::from_str(include_str!("../../../android/gradle/libs.versions.toml"))
            .context("Read Android toolchain from android/gradle/libs.versions.toml")?;
    Ok(catalog.versions)
}
