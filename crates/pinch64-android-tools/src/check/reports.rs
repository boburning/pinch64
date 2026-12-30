// SPDX-License-Identifier: GPL-3.0-or-later

use crate::PACKAGE;
use anyhow::{Context, Result, ensure};
use roxmltree::Document;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const CASES: &str = include_str!("cases.txt");
const GAME_ONLY: [&str; 5] = [
    "AudioFocusTest",
    "AudioStreamTest",
    "DocumentChoiceTest",
    "FileShortcutTest",
    "ShortcutStorageTest",
];

fn suite(text: &str) -> Result<(String, BTreeSet<String>)> {
    let tree = Document::parse(text)?;
    let root = tree.root_element();
    ensure!(root.has_tag_name("testsuite"), "Expected testsuite");
    let name = root.attribute("name").context("Missing suite name")?;
    let count = |label: &str| -> Result<usize> {
        Ok(root
            .attribute(label)
            .with_context(|| format!("Missing {name} {label} count"))?
            .parse()?)
    };
    for label in ["skipped", "failures", "errors"] {
        ensure!(count(label)? == 0, "{name} has {label}");
    }
    let mut methods = BTreeSet::new();
    for case in root.children().filter(|n| n.has_tag_name("testcase")) {
        let method = case.attribute("name").context("Missing case name")?;
        ensure!(
            !method.is_empty() && methods.insert(method.to_owned()),
            "Empty or repeated test in {name}"
        );
        ensure!(
            case.attribute("classname") == Some(name)
                && !case
                    .children()
                    .any(|c| matches!(c.tag_name().name(), "failure" | "error" | "skipped")),
            "Unsuccessful test in {name}"
        );
    }
    ensure!(
        !methods.is_empty() && count("tests")? == methods.len(),
        "Incomplete suite {name}"
    );
    Ok((name.into(), methods))
}

pub(super) fn inspect(dir: &Path, game: bool) -> Result<Value> {
    let mut suites = BTreeMap::new();
    for entry in fs::read_dir(dir.join("test-results/testDebugUnitTest"))? {
        let path = entry?.path();
        if !path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("TEST-") && s.ends_with(".xml"))
        {
            continue;
        }
        let (name, methods) = suite(&fs::read_to_string(&path)?)
            .with_context(|| format!("Inspect {}", path.display()))?;
        ensure!(
            suites.insert(name.clone(), methods).is_none(),
            "Repeated suite {name}"
        );
    }
    for test in CASES.lines() {
        let (name, case) = test.split_once('.').context("Invalid case manifest")?;
        let methods = suites.get(&format!("{PACKAGE}.{name}"));
        if !game && GAME_ONLY.contains(&name) {
            ensure!(methods.is_none(), "Unexpected game suite {name}");
        } else {
            ensure!(methods.is_some_and(|m| m.contains(case)), "Missing {test}");
        }
    }
    let mut native = suites
        .get(&format!("{PACKAGE}.NativeLibraryTest"))
        .context("Missing JNI suite")?
        .clone();
    if game {
        let storage = suites
            .get(&format!("{PACKAGE}.ShortcutStorageTest"))
            .context("Missing shortcut JNI suite")?;
        native.extend(
            storage
                .iter()
                .map(|name| format!("ShortcutStorageTest.{name}")),
        );
    }
    let lint = fs::read_to_string(dir.join("reports/lint-results-debug.xml"))?;
    let tree = Document::parse(&lint)?;
    let root = tree.root_element();
    ensure!(root.has_tag_name("issues"), "Missing lint results");
    let mut warnings = 0;
    for issue in root.children().filter(|n| n.has_tag_name("issue")) {
        match issue.attribute("severity") {
            Some("Warning") => warnings += 1,
            Some("Information") => (),
            _ => anyhow::bail!("Lint reported an error or unknown severity"),
        }
    }
    Ok(
        json!({"jvm_passed":suites.values().map(BTreeSet::len).sum::<usize>(),
        "jni_passed":native,"lint_warnings":warnings}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path, game: bool) -> Result<()> {
        let reports = dir.join("test-results/testDebugUnitTest");
        fs::create_dir_all(&reports)?;
        let mut suites: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for test in CASES.lines() {
            let (name, case) = test.split_once('.').unwrap();
            if game || !GAME_ONLY.contains(&name) {
                suites.entry(name).or_default().push(case);
            }
        }
        for (name, methods) in suites {
            let full = format!("{PACKAGE}.{name}");
            let cases = methods
                .iter()
                .map(|method| format!(r#"<testcase name="{method}" classname="{full}"/>"#))
                .collect::<String>();
            fs::write(
                reports.join(format!("TEST-{name}.xml")),
                format!(
                    r#"<testsuite tests="{}" name="{full}" skipped="0" failures="0" errors="0">{cases}</testsuite>"#,
                    methods.len()
                ),
            )?;
        }
        fs::create_dir_all(dir.join("reports"))?;
        fs::write(
            dir.join("reports/lint-results-debug.xml"),
            r#"<issues><issue severity="Warning"/></issues>"#,
        )?;
        Ok(())
    }

    #[test]
    fn full_inventory_is_configuration_specific_and_cannot_be_replaced_by_counts() -> Result<()> {
        for game in [false, true] {
            let dir = tempfile::tempdir()?;
            fixture(dir.path(), game)?;
            let report = inspect(dir.path(), game)?;
            assert_eq!(report["jvm_passed"], if game { 71 } else { 37 });
            assert_eq!(
                report["jni_passed"].as_array().unwrap().len(),
                if game { 7 } else { 4 }
            );
            assert_eq!(report["lint_warnings"], 1);
            assert!(inspect(dir.path(), !game).is_err());
            let tests = dir
                .path()
                .join("test-results/testDebugUnitTest/TEST-NativeLibraryTest.xml");
            let text = fs::read_to_string(&tests)?;
            for broken in [
                text.replace("skipped=\"0\"", "skipped=\"1\""),
                text.replace("/>", "><skipped/></testcase>"),
                text.replace("aRestoredStateContinuesWithTheSameTrace", "anotherTest"),
            ] {
                fs::write(&tests, broken)?;
                assert!(inspect(dir.path(), game).is_err());
            }
            fs::write(tests, text)?;
            let lint = dir.path().join("reports/lint-results-debug.xml");
            fs::write(&lint, r#"<issues><issue severity="Error"/></issues>"#)?;
            assert!(inspect(dir.path(), game).is_err());
            fs::remove_file(lint)?;
            assert!(inspect(dir.path(), game).is_err());
        }
        Ok(())
    }
}
