// SPDX-License-Identifier: GPL-3.0-or-later

//! Inputs shared by developer checks. Gradle owns Android versions.

use anyhow::{Context, Result};

pub fn android_property(key: &str) -> Result<&'static str> {
    include_str!("../../../android/gradle.properties")
        .lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(name, value)| (name == key).then_some(value))
        .with_context(|| format!("Missing {key} in android/gradle.properties"))
}
