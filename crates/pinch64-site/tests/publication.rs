// SPDX-License-Identifier: GPL-3.0-or-later

//! Run the actual offline CLI on the current public inventory. Validate joins
//! across all representations without freezing changing observation totals.

use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn build(directory: &Path, raw: &[u8], paginated: bool) -> Output {
    let source = directory.join("release pages.json");
    fs::write(&source, raw).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_pinch64-site"));
    if paginated {
        command.arg("--paginated");
    }
    command
        .current_dir(directory)
        .args([
            "--source-revision",
            &"a".repeat(40),
            "--generated-at",
            "2026-12-14T17:00:00Z",
        ])
        .arg("--releases")
        .arg(&source)
        .args(["--output", "public site"])
        .output()
        .unwrap()
}

fn snapshot(directory: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(directory.join("public site"))
        .unwrap()
        .map(|item| {
            let file = item.unwrap();
            (
                file.file_name().into_string().unwrap(),
                fs::read(file.path()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn reproducible_build_preserves_last_good_artifact_on_invalid_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let first = build(dir.path(), b"[]", false);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let expected = snapshot(dir.path());
    let second = build(dir.path(), br#"[{"draft":true,"name":"private"}][]"#, true);
    assert!(second.status.success());
    assert_eq!(first.stdout, second.stdout);
    assert!(
        expected == snapshot(dir.path()),
        "draft metadata must not enter the site or its fingerprint"
    );
    for invalid in ["", "{}", "[{\"draft\":true,\"draft\":false}]"] {
        let result = build(dir.path(), invalid.as_bytes(), true);
        assert_eq!(result.status.code(), Some(1));
        assert!(expected == snapshot(dir.path()));
    }
}

fn ids(source: &str) -> BTreeSet<&str> {
    let mut seen = BTreeSet::new();
    let pattern = Regex::new(r#"\sid="([^"]+)""#).unwrap();
    for id in pattern.captures_iter(source) {
        let key = id.get(1).unwrap().as_str();
        assert!(seen.insert(key), "duplicate id {key}");
    }
    seen
}

#[test]
fn every_local_link_and_catalog_target_resolves_to_the_same_live_record() {
    let dir = tempfile::tempdir().unwrap();
    let build = build(dir.path(), b"[]", false);
    assert!(build.status.success());
    let files = snapshot(dir.path());
    let mut names = [
        "index.html",
        "style.css",
        "app.js",
        ".nojekyll",
        "site.json",
        "catalog.html",
        "catalog.js",
        "n64.csv",
    ];
    names.sort();
    assert_eq!(files.keys().map(String::as_str).collect::<Vec<_>>(), names);
    let get = |name: &str| std::str::from_utf8(&files[name]).unwrap();
    let index = get("index.html");
    let empty = index
        .split_once(r#"id="filter-empty""#)
        .unwrap()
        .1
        .split_once("</div>")
        .unwrap()
        .0;
    assert!(empty.contains("unknown, not broken"));
    assert!(get("app.js").contains("unknown, not broken"));
    let catalog = get("catalog.html");
    let csv = get("n64.csv");
    let metadata: Value = serde_json::from_slice(&files["site.json"]).unwrap();
    assert_eq!(metadata["producer"], "pinch64-public-site/v1");
    assert_eq!(metadata["source_revision"], "a".repeat(40));
    assert_eq!(metadata["release_tags"], json!([]));
    assert!(csv.starts_with("\u{feff}no_intro_name,evidence,observations,record,archive_id,"));
    let pages = BTreeMap::from([("index.html", ids(index)), ("catalog.html", ids(catalog))]);
    let links = Regex::new(r#"\s(?:href|src)="([^"]+)""#).unwrap();
    for (file, html) in [("index.html", index), ("catalog.html", catalog)] {
        for link in links.captures_iter(html) {
            let href = &link[1];
            if href.starts_with("https://") {
                continue;
            }
            let (path, fragment) = href.split_once('#').unwrap_or((href, ""));
            let name = path.split('?').next().unwrap().trim_start_matches("./");
            let target = if name.is_empty() { file } else { name };
            assert!(
                files.contains_key(target),
                "{file} references missing {target}"
            );
            if !fragment.is_empty() {
                assert!(
                    pages[target].contains(fragment),
                    "{file} references missing {href}"
                );
            }
        }
    }
    let source: Value =
        serde_json::from_slice(&fs::read(root().join("docs/compatibility.json")).unwrap()).unwrap();
    let revisions = source["revisions"].as_array().unwrap();
    let mut checked = 0;
    for item in revisions
        .iter()
        .flat_map(|rev| rev["observations"].as_array().unwrap())
    {
        assert!(
            pages["index.html"]
                .contains(format!("observation-{}", item["id"].as_str().unwrap()).as_str())
        );
        checked += 1;
    }
    assert_eq!(metadata["revision_entries"], revisions.len());
    assert_eq!(metadata["observations"], checked);
    assert_eq!(
        metadata["catalog"]["archives"],
        pages["catalog.html"]
            .iter()
            .filter(|id| id.starts_with("archive-"))
            .count()
    );
    let record = Regex::new(r",https://boburning\.github\.io/pinch64/#([^,]+),([0-9]+),").unwrap();
    let mut count = 0;
    for link in record.captures_iter(csv) {
        let (anchor, archive) = (&link[1], &link[2]);
        let row = catalog
            .split_once(&format!(r#"id="archive-{archive}""#))
            .unwrap()
            .1
            .split_once("</li>")
            .unwrap()
            .0;
        assert!(
            row.contains(&format!("index.html#{anchor}")),
            "archive {archive} differs in CSV and HTML"
        );
        assert!(pages["index.html"].contains(anchor));
        count += 1;
    }
    assert_eq!(metadata["catalog"]["linked_archives"], count);
}

#[test]
fn browser_edition_matching() {
    match Command::new("node")
        .arg(root().join("tools/site/test_search.js"))
        .status()
    {
        Ok(status) => assert!(status.success()),
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && std::env::var_os("GITHUB_ACTIONS").is_none() =>
        {
            eprintln!("Skipping the browser edition matcher. Node.js is unavailable.");
        }
        Err(error) => panic!("could not run Node.js: {error}"),
    }
}

#[test]
fn approved_packages_drive_navigation_downloads_and_the_snapshot_together() {
    const REPO: &str = "https://github.com/boburning/pinch64";
    let dir = tempfile::tempdir().unwrap();
    let approved = |tag: &str, preview: bool| {
        json!({
            "tag_name":tag,"draft":false,"prerelease":preview,
            "published_at":"2026-12-12T12:00:00Z",
            "html_url":format!("{REPO}/releases/tag/{tag}"),
            "assets":[{
                "name":"core.zip","label":"Pinch64 package: Linux libretro core",
                "size":1234,"state":"uploaded",
                "browser_download_url":format!("{REPO}/releases/download/{tag}/core.zip")
            }]
        })
    };
    let generate = |releases: Value, action: &str| {
        let result = build(dir.path(), &serde_json::to_vec(&releases).unwrap(), false);
        assert!(result.status.success(), "{result:?}");
        let files = snapshot(dir.path());
        let page = String::from_utf8(files["index.html"].clone()).unwrap();
        assert!(page.contains(&format!(r##"<a href="#downloads">{action}</a>"##)));
        assert!(page.contains(&format!(r#"<h2 id="downloads-heading">{action}</h2>"#)));
        assert_eq!(
            page.matches(&format!(r#"href="{REPO}/releases""#)).count(),
            1
        );
        assert_eq!(
            page.matches("tools/package/README.md#build-the-desktop-player")
                .count(),
            1
        );
        let metadata: Value = serde_json::from_slice(&files["site.json"]).unwrap();
        let hash = metadata["release_snapshot_sha256"]
            .as_str()
            .unwrap()
            .to_owned();
        (page, hash)
    };

    let preview = approved("v1-preview", true);
    let mut stable = approved("v1", false);
    let mut unapproved = stable.clone();
    unapproved["assets"][0]["label"] = Value::Null;
    for releases in [json!([]), json!([unapproved])] {
        let (page, _) = generate(releases, "Build from source");
        assert!(!page.contains("/releases/download/"));
    }
    let (page, _) = generate(json!([preview]), "View preview");
    assert!(!page.contains("<h3>Stable</h3>"));
    // Compatibility notes can legitimately mention the desktop player.
    let downloads = page
        .split_once(r#"id="downloads""#)
        .unwrap()
        .1
        .split_once("</section>")
        .unwrap()
        .0;
    assert!(downloads.contains("Linux libretro core") && !downloads.contains("desktop player"));
    assert!(page.contains(&format!(
        r#"href="{REPO}/releases/download/v1-preview/core.zip""#
    )));

    let mut hashes = BTreeSet::new();
    for digest in [None, Some("a".repeat(64)), Some("b".repeat(64))] {
        stable["assets"][0]["digest"] = json!(digest.as_ref().map(|d| format!("sha256:{d}")));
        let (page, hash) = generate(json!([preview, stable]), "View downloads");
        assert!(page.contains(&format!(r#"href="{REPO}/releases/download/v1/core.zip""#)));
        assert!(
            hashes.insert(hash),
            "a changed asset digest must change the fingerprint"
        );
        if let Some(digest) = digest {
            assert!(page.contains(&format!("SHA-256 <code>{digest}</code>")));
        } else {
            assert!(!page.contains("SHA-256 <code>"));
        }
    }
    let previous = snapshot(dir.path());
    stable["assets"][0]["digest"] = json!("sha256:broken");
    let bad = build(dir.path(), &serde_json::to_vec(&[stable]).unwrap(), false);
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("asset.digest"));
    assert!(previous == snapshot(dir.path()));
}
