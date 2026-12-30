// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use serde_json::{Value, json};
use tempfile::TempDir;

const SOURCE: &str = ".agents/skills/example/SKILL.md";
const TARGET: &str = ".claude/skills/example/SKILL.md";
const RECORD: &str = "tools/skills/provenance.json";
const BODY: &str = "---\nname: example\ndescription: \"A focused example.\"\n---\n\n# Example\n\nObserve the case.\n";

fn fixture() -> Result<TempDir> {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    for path in [SOURCE, RECORD] {
        fs::create_dir_all(root.join(path).parent().unwrap())?;
    }
    fs::write(root.join(SOURCE), BODY)?;
    fs::write(root.join(RECORD), r#"{"version":1,"adaptations":[]}"#)?;
    Ok(folder)
}

#[test]
fn checks_drift_without_writes_and_never_removes_unknown_files() -> Result<()> {
    let dir = fixture()?;
    let root = dir.path();
    assert!(maintain(root, false).is_err());
    assert!(!root.join(".claude").exists());
    assert_eq!(maintain(root, true)?, (1, 1));
    assert_eq!(maintain(root, true)?, (1, 0));
    fs::write(root.join(SOURCE), BODY.replace("Observe", "Inspect"))?;
    assert!(maintain(root, false).is_err());
    let extra = root.join(".claude/skills/unknown/SKILL.md");
    fs::create_dir(extra.parent().unwrap())?;
    fs::write(&extra, "preserve")?;
    assert!(maintain(root, true).is_err());
    assert_eq!(fs::read_to_string(extra)?, "preserve");
    assert_eq!(fs::read_to_string(root.join(TARGET))?, BODY);
    Ok(())
}

#[test]
fn invalid_inputs_never_reach_the_writer() -> Result<()> {
    let dir = fixture()?;
    let root = dir.path();
    let extra = root.join(SOURCE).with_file_name("install.sh");
    fs::write(&extra, "exit 0\n")?;
    assert!(maintain(root, true).is_err());
    fs::remove_file(extra)?;
    for changed in [
        BODY.replace("\n---\n\n", "\nallowed-tools: Bash\n---\n\n"),
        BODY.replace("A focused example.", ""),
        BODY.replace("example\n", "other\n"),
        format!("{BODY}\n[missing](../../../absent.md)\n"),
        format!("{BODY}\n!`unreviewed-command`"),
        format!("{BODY}\n[TODO"),
    ] {
        fs::write(root.join(SOURCE), changed)?;
        assert!(maintain(root, true).is_err());
    }
    assert!(!root.join(".claude").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_link_cannot_redirect_refresh() -> Result<()> {
    let dir = fixture()?;
    let root = dir.path();
    let outside = root.join("unrelated");
    fs::create_dir(&outside)?;
    std::os::unix::fs::symlink(&outside, root.join(".claude"))?;
    assert!(maintain(root, true).is_err());
    assert_eq!(fs::read_dir(&outside)?.count(), 0);
    fs::remove_file(root.join(".claude"))?;
    maintain(root, true)?;
    let independent = outside.join("keep");
    fs::hard_link(root.join(TARGET), &independent)?;
    fs::write(root.join(SOURCE), BODY.replace("Observe", "Inspect"))?;
    assert_eq!(maintain(root, true)?, (1, 1));
    assert_eq!(fs::read_to_string(independent)?, BODY);
    Ok(())
}

#[test]
fn provenance_and_exact_license_precede_refresh() -> Result<()> {
    let dir = fixture()?;
    let root = dir.path();
    let path = root.join(SOURCE).with_file_name("LICENSE.txt");
    let notice = b"Example notice\n";
    fs::write(&path, notice)?;
    assert!(maintain(root, true).is_err());
    let mut record = json!({"version":1,"adaptations":[{"skill":"example","revision":"a".repeat(40),
        "source_sha256":"b".repeat(64),"license_sha256":hex::encode(Sha256::digest(notice))}]});
    fs::write(root.join(RECORD), record.to_string())?;
    assert_eq!(maintain(root, true)?, (1, 2));
    assert_eq!(maintain(root, false)?, (1, 0));
    fs::write(&path, "changed")?;
    assert!(maintain(root, true).is_err());
    assert_eq!(
        fs::read(root.join(TARGET).with_file_name("LICENSE.txt"))?,
        notice
    );
    fs::write(path, notice)?;
    record["adaptations"][0]["revision"] = json!("unpinned");
    fs::write(root.join(RECORD), record.to_string())?;
    assert!(maintain(root, true).is_err());
    Ok(())
}

#[test]
fn markdown_fragments_ignore_fences_and_disambiguate_duplicates() -> Result<()> {
    let dir = fixture()?;
    let root = dir.path();
    fs::write(
        root.join("guide.md"),
        "## Run: A/B\n## Run: A/B ##\n~~~sh\n# Example only\n~~~\n",
    )?;
    fs::write(root.join("tool"), "never run")?;
    let source = format!(
        "{BODY}\n[self](#example) [guide](../../../guide.md#run-ab-1) [tool](../../../tool) [external](https://example.org/#other)\n"
    );
    fs::write(root.join(SOURCE), &source)?;
    maintain(root, true)?;
    for bad in ["example-only", "renamed"] {
        fs::write(root.join(SOURCE), source.replace("run-ab-1", bad))?;
        assert!(maintain(root, true).is_err());
    }
    fs::remove_file(root.join("tool"))?;
    fs::write(root.join(SOURCE), &source)?;
    assert!(maintain(root, true).is_err());
    assert_eq!(fs::read_to_string(root.join(TARGET))?, source);
    Ok(())
}

#[test]
fn historical_evaluation_evidence_keeps_prompts_criteria_and_license() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/skills/evals");
    let record = fs::read(path.join("retired-qml/provenance.json"))?;
    assert_eq!(
        hex::encode(Sha256::digest(&record)),
        "4f2abc857db5455c492a21d5ef827efa09f014e752c5549bf6d0b818ee86482d"
    );
    let record: Record = serde_json::from_slice(&record)?;
    assert_eq!(record.adaptations.len(), 1);
    assert_eq!(
        hex::encode(Sha256::digest(fs::read(
            path.join("retired-qml/LICENSE.txt")
        )?)),
        record.adaptations[0].license_sha256
    );
    let tasks: Vec<Value> = serde_json::from_slice(&fs::read(path.join("tasks.json"))?)?;
    let results: Value = serde_json::from_slice(&fs::read(path.join("results.json"))?)?;
    let rubric = fs::read_to_string(path.join("criteria.md"))?.to_lowercase();
    let mut ids = BTreeSet::new();
    for t in &tasks {
        let key = t["id"].as_str().unwrap();
        assert!(!key.trim().is_empty() && ids.insert(key));
        assert!(!t["prompt"].as_str().unwrap().trim().is_empty());
        assert!(
            rubric
                .lines()
                .any(|line| line.starts_with(&format!("- {}: ", key.to_lowercase())))
        );
    }
    let recorded: BTreeSet<_> = results["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["tasks"].as_array().unwrap())
        .map(|s| s.as_str().unwrap())
        .collect();
    assert!(!recorded.is_empty() && recorded.is_subset(&ids));
    for field in ["criteria", "selections"] {
        assert_eq!(
            recorded,
            results[field]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect()
        );
    }
    Ok(())
}

#[test]
fn guides_need_every_local_file_folder_heading_and_anchor() -> Result<()> {
    let dir = fixture()?;
    let root = dir.path();
    fs::create_dir_all(root.join("docs/audits"))?;
    fs::create_dir_all(root.join("crates/example/src"))?;
    fs::write(root.join("crates/example/README.md"), "# Example\n")?;
    fs::write(
        root.join("docs/GUIDE.md"),
        "# Guide\n\n<a id=\"kept-name\"></a>\n## Renamed later\n\n~~~md\n<a id=\"example-only\"></a>\n~~~\n",
    )?;
    // A dated record may point at a heading that no longer exists.
    fs::write(
        root.join("docs/audits/old.md"),
        "[gone](../GUIDE.md#gone)\n",
    )?;
    let entry = "[guide](docs/GUIDE.md#renamed-later) [anchor](docs/GUIDE.md#kept-name) \
                 [folder](crates/example/src) [readme](crates/example/README.md#example) \
                 [external](https://example.org/#other) [mail](mailto:someone@example.org)\n\
                 ```md\n[example only](docs/NOWHERE.md#nothing)\n```\n";
    fs::write(root.join("AGENTS.md"), entry)?;
    assert_eq!(guides(root)?, 3);
    for (good, bad) in [
        ("#renamed-later", "#original-name"),
        ("#kept-name", "#example-only"),
        ("crates/example/src)", "crates/example/missing)"),
        ("crates/example/src)", "crates/example/src#example)"),
        ("docs/GUIDE.md#kept", "docs/MOVED.md#kept"),
        // Outside the fence the example is a reference like any other.
        ("```md\n", "\n"),
        // An open fence would hide whatever follows it.
        ("\n```\n", "\n"),
    ] {
        fs::write(root.join("AGENTS.md"), entry.replace(good, bad))?;
        assert!(guides(root).is_err(), "{bad}");
    }
    // A skill still names files only.
    fs::write(root.join("AGENTS.md"), entry)?;
    fs::write(
        root.join(SOURCE),
        format!("{BODY}\n[folder](../../../crates/example/src)\n"),
    )?;
    assert!(maintain(root, true).is_err());
    Ok(())
}

/// A checkout inside a canonical folder, with one guide and a file outside.
fn checkout() -> Result<(TempDir, PathBuf)> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?.join("checkout");
    fs::create_dir_all(root.join("docs").join("audits"))?;
    fs::write(root.join("docs").join("GUIDE.md"), "# Guide\n")?;
    fs::write(root.with_file_name("outside.md"), "# Outside\n")?;
    Ok((dir, root))
}

fn link(root: &Path, link: &str) -> Result<()> {
    let source = root.join("docs").join("audits").join("note.md");
    let body = format!("[text]({link})\n");
    links::check(root, &source, &body, &mut BTreeMap::new(), true)
}

#[test]
fn a_link_resolves_segment_by_segment_and_cannot_climb_above_the_root() -> Result<()> {
    let (_dir, root) = checkout()?;
    for inside in [
        "../GUIDE.md",
        "./.././GUIDE.md#guide",
        "../audits/..//GUIDE.md",
        "..",
        "../../docs/",
    ] {
        link(&root, inside)?;
    }
    assert!(link(&root, "../MISSING.md").is_err());
    assert!(link(&root, "../GUIDE.md#missing").is_err());
    // The last two name the guide itself, by leaving the root and by an
    // absolute path. Neither works in another checkout.
    let absolute = root.join("docs").join("GUIDE.md").display().to_string();
    for outside in [
        "../../../outside.md",
        "../../../checkout/docs/GUIDE.md",
        "/docs/GUIDE.md",
        absolute.as_str(),
    ] {
        let error = format!("{:#}", link(&root, outside).unwrap_err());
        assert!(
            error.contains(&format!("external local reference {outside}")),
            "{error}"
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_symlink_inside_the_root_cannot_lead_a_link_out_of_it() -> Result<()> {
    let (_dir, root) = checkout()?;
    std::os::unix::fs::symlink(root.parent().unwrap(), root.join("docs").join("out"))?;
    assert!(root.join("docs/out/outside.md").is_file());
    assert!(link(&root, "../out/outside.md").is_err());
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_link_with_forward_slashes_resolves_from_a_verbatim_source_path() -> Result<()> {
    let (_dir, root) = checkout()?;
    assert!(root.to_str().unwrap().starts_with(r"\\?\"));
    link(&root, "../GUIDE.md#guide")?;
    link(&root, "./../../docs/audits/../GUIDE.md")?;
    assert!(link(&root, "../../../outside.md").is_err());
    Ok(())
}
