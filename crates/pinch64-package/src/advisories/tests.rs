// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use serde_json::json;

fn diagnostic(kind: &str) -> Value {
    json!({"type":"diagnostic","fields":{
        "severity":"error","code":kind,"message":"A notice",
        "advisory":{"id":"RUSTSEC-2026-0740"},"notes":["ID: x","Solution: Upgrade to >=5.19.2"],
        "graphs":[{"Krate":{"name":"zbus","version":"5.19.1"},
            "parents":[{"Krate":{"name":"slint","version":"1.0.0"}}]}]
    }})
}

fn summary(errors: usize) -> Value {
    json!({"type":"summary","fields":{"advisories":{"errors":errors}}})
}
fn log(item: Value, count: usize) -> String {
    format!("{item}\n{}", summary(count))
}

#[test]
fn all_known_errors_count_and_unknown_errors_are_inconclusive() -> Result<()> {
    for kind in KINDS {
        let found = findings(false, &log(diagnostic(kind), 1))?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, kind);
        assert_eq!(found[0].id.as_deref(), Some("RUSTSEC-2026-0740"));
        assert_eq!(found[0].package, "zbus 5.19.1");
        assert_eq!(found[0].used_by, ["slint 1.0.0"]);
        assert_eq!(
            found[0].fix.as_deref(),
            Some("Solution: Upgrade to >=5.19.2")
        );
    }
    let mut row = diagnostic("yanked");
    row["fields"]["advisory"] = Value::Null;
    assert!(findings(false, &log(row.clone(), 1))?[0].id.is_none());
    row["fields"]["severity"] = json!("note");
    assert!(findings(true, &log(row, 0))?.is_empty());
    for (ok, stderr) in [
        (true, String::new()),
        (false, String::new()),
        (true, log(diagnostic("notice"), 1)),
        (false, summary(0).to_string()),
        (true, summary(1).to_string()),
        (true, log(summary(0), 0)),
        (false, log(diagnostic("notice"), 2)),
        (false, log(diagnostic("unknown"), 1)),
        (
            false,
            log(
                json!({"type":"diagnostic","fields":{"severity":"error","code":"notice"}}),
                1,
            ),
        ),
    ] {
        assert!(findings(ok, &stderr).is_err(), "accepted {stderr}");
    }
    Ok(())
}

#[test]
fn check_both_graphs_once_and_include_changed_patch_entries() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let db = root.join("advisory-db-test/crates");
    fs::create_dir_all(db.join("rfd"))?;
    let mut commands = Vec::new();
    let clean = lookup(root, root, |command| {
        commands.push(command.get_args().map(|s| s.to_owned()).collect::<Vec<_>>());
        Ok((true, summary(0).to_string()))
    })?;
    assert!(clean.is_empty());
    assert_eq!(commands.len(), 2);
    for command in &commands {
        assert!(command.contains(&"--locked".into()));
        assert_eq!(command[command.len() - 2..], ["check", "advisories"]);
    }
    assert!(commands[1].contains(&root.join(RESEARCH).into_os_string()));
    fs::write(db.join("rfd/new.md"), b"new")?;
    let found = lookup(root, root, |_| Ok((false, log(diagnostic("notice"), 1))))?;
    assert_eq!(found.len(), 2);
    assert_eq!(found[1].package, "rfd 0.18.0");
    assert!(found[1].title.contains("new.md"));
    fs::create_dir_all(root.join("advisory-db-another/crates"))?;
    assert!(patch_findings(root, REVIEWS).is_err());
    Ok(())
}

#[test]
fn source_review_is_independent_of_the_database_and_rejects_duplicate_sources() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut trees = Vec::new();
    for (_, _, path) in PATCHED_SOURCES {
        let dir = temp.path().join(path);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("lib.rs"), path)?;
        trees.push(source_tree_sha256(&dir)?);
    }
    let reviews = PATCHED_SOURCES
        .iter()
        .zip(&trees)
        .map(|(&(name, version, _), tree)| Review {
            name,
            version,
            tree,
            entries: &[],
        })
        .collect::<Vec<_>>();
    let sources = PATCHED_SOURCES
        .iter()
        .map(|(name, version, _)| json!({"name":name,"version":version,"source":null}))
        .collect::<Vec<_>>();
    check_sources(temp.path(), &sources, &reviews)?;
    assert!(check_sources(temp.path(), &sources, &reviews[1..]).is_err());
    assert!(patch_findings(temp.path(), &reviews).is_err());
    for (index, (_, _, path)) in PATCHED_SOURCES.iter().enumerate() {
        let mut registry = sources.clone();
        registry[index]["source"] = json!("registry");
        let mut absent = sources.clone();
        absent.remove(index);
        let mut duplicate = registry.clone();
        duplicate.push(sources[index].clone());
        for graph in [absent, registry, duplicate] {
            assert!(check_sources(temp.path(), &graph, &reviews).is_err());
        }
        let file = temp.path().join(path).join("lib.rs");
        fs::write(&file, b"changed")?;
        assert!(check_sources(temp.path(), &sources, &reviews).is_err());
        fs::write(&file, path)?;
    }
    Ok(())
}

#[test]
fn changes_to_known_entries_include_their_removal() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("advisory-db-test/crates/rfd");
    fs::create_dir_all(&dir)?;
    let note = dir.join("notice.md");
    fs::write(&note, b"known")?;
    let hash = sha256(&note)?;
    let review = [Review {
        name: "rfd",
        version: "0.18.0",
        tree: "",
        entries: &[("notice.md", &hash)],
    }];
    assert!(patch_findings(temp.path(), &review)?.is_empty());
    fs::write(&note, b"changed")?;
    assert_eq!(patch_findings(temp.path(), &review)?.len(), 1);
    fs::remove_file(&note)?;
    assert_eq!(patch_findings(temp.path(), &review)?.len(), 1);
    assert!(patch_findings(temp.path(), REVIEWS)?.is_empty());
    fs::remove_dir(&dir)?;
    assert_eq!(patch_findings(temp.path(), &review)?.len(), 1);
    assert!(patch_findings(temp.path(), REVIEWS)?.is_empty());
    Ok(())
}

#[test]
fn no_report_on_incomplete_lookup_or_overwrite() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let file = temp.path().join("report with spaces");
    assert!(write_report(root, &file, || anyhow::bail!("incomplete")).is_err());
    assert!(!file.exists());
    alert::from_file(&file)?;
    assert!(write_report(root, &file, || Ok(vec![]))?);
    let report: Report = serde_json::from_slice(&fs::read(&file)?)?;
    assert!(report.findings.is_empty());
    assert!(write_report(root, &file, || panic!()).is_err());
    fs::remove_file(&file)?;
    assert!(!write_report(root, &file, || findings(
        false,
        &log(diagnostic("notice"), 1)
    ))?);
    assert!(file.exists());
    Ok(())
}

#[test]
fn failed_lookups_reach_the_main_alert_without_exposing_a_token_during_build() {
    let text = include_str!("../../../../.github/workflows/advisories.yml");
    let (lookup, alert) = text
        .split_once("      - name: Record the result in the alert issue\n")
        .unwrap();
    assert!(lookup.contains("          ref: ${{ github.ref }}\n"));
    assert!(lookup.contains("cargo build --locked -p pinch64-package"));
    assert!(lookup.contains("target/debug/pinch64-package advisories check"));
    assert!(!lookup.contains("github.token"));
    assert!(alert.contains("        if: ${{ !cancelled() && github.ref == 'refs/heads/main' }}\n"));
    assert!(alert.contains("GH_TOKEN: ${{ github.token }}"));
    assert!(alert.contains("target/debug/pinch64-package advisories alert"));
}
