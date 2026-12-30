// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use downloads::{public_releases, release_pages, render_downloads};

fn asset(tag: &str, name: &str, label: &str) -> Value {
    json!({"name":name,"label":format!("Pinch64 package: {label}"),"size":1234,"state":"uploaded",
        "browser_download_url":format!("{REPO}/releases/download/{tag}/{name}")})
}

fn release(tag: &str, preview: bool, assets: Vec<Value>) -> Value {
    json!({"tag_name":tag,"draft":false,"prerelease":preview,"published_at":"2026-12-12T12:00:00Z",
        "html_url":format!("{REPO}/releases/tag/{tag}"),"assets":assets})
}

fn render(snapshot: Value) -> (&'static str, String) {
    render_downloads(&public_releases(&snapshot).unwrap())
}

#[test]
fn explicit_approval_is_required_and_never_overrides_auxiliary_file_types() {
    let mut unlabeled = asset("v1", "player.zip", "Windows");
    unlabeled["label"] = Value::Null;
    let mut assets = vec![unlabeled];
    for name in [
        "source.tar.gz",
        "musl-1.1.tar.gz",
        "a-symbols.zip",
        "SHA256SUMS",
        "build-log.txt",
        "SBOM.zip",
        "fuse-3.tar.gz",
    ] {
        assets.push(asset("v1", name, "Windows"));
    }
    let (action, html) = render(json!([release("v1", false, assets)]));
    assert_eq!(action, "Build from source");
    assert!(!html.contains("player.zip") && html.contains("No application downloads"));
    assert!(render(json!([])).1.contains("No public releases"));
}

#[test]
fn preview_and_stable_choose_independent_latest_approved_assets() {
    let mut previous = release("v1", false, vec![asset("v1", "portable.AppImage", "Linux")]);
    previous["published_at"] = json!("2026-12-10T00:00:00Z");
    let mut newer = release("v2", false, vec![]);
    let preview = release("v3", true, vec![asset("v3", "player.zip", "Windows")]);
    let sources = release("sources", false, vec![]);
    let draft = json!({"draft":true,"name":"private"});
    let (action, html) = render(json!([draft, previous, newer, preview, sources]));
    assert_eq!(action, "View downloads");
    assert!(
        html.contains("Newer release")
            && html.contains("portable.AppImage")
            && html.contains("player.zip")
    );
    assert!(!html.contains("private") && !html.contains("releases/tag/sources"));
    newer["assets"] = json!([asset("v2", "windows.zip", "Windows")]);
    let (_, html) = render(json!([previous, newer]));
    assert!(html.contains("No Linux player") && !html.contains("portable.AppImage"));
    let (action, html) = render(json!([preview]));
    assert_eq!(action, "View preview");
    assert!(html.contains("/blob/v3/tools/package/PLAYER.md"));
}

#[test]
fn archive_core_and_other_packages_never_imply_unavailable_players() {
    let core = asset("v1", "core.zip", "Windows libretro");
    let other = asset("v1", "portable.unknown", "Other");
    let (_, html) = render(json!([release("v1", false, vec![core.clone(), other])]));
    assert!(html.contains("No standalone player") && html.contains("Other approved packages"));
    assert!(!html.contains("player guide") && !html.contains("pinch64.exe"));
    let mut archive = asset("v1", "player.tar.gz", "Linux archive");
    archive["digest"] = json!(format!("sha256:{}", "a".repeat(64)));
    let (_, html) = render(json!([release("v1", false, vec![core, archive])]));
    assert!(
        html.contains("Without FUSE")
            && html.contains("No Linux AppImage")
            && html.contains("1,234 bytes")
    );
    assert!(html.contains("SHA-256 <code>") && html.contains("No Windows player"));
}

#[test]
fn malformed_or_ambiguous_snapshots_must_not_become_empty_states() {
    assert_eq!(release_pages(b"[]").unwrap(), json!([]));
    assert_eq!(release_pages(b"[1][2,3]\n[]").unwrap(), json!([1, 2, 3]));
    for pages in ["", "{}", "[] [", "[][{\"a\":1,\"a\":2}]", "[]null"] {
        assert!(release_pages(pages.as_bytes()).is_err());
    }
    let file = asset("v1", "player.zip", "Windows");
    let valid = release("v1", false, vec![file.clone()]);
    for bad in [
        json!({"message":"unavailable"}),
        json!([valid, valid]),
        json!([{"draft":null}]),
        json!([release("v1", false, vec![file.clone(), file])]),
    ] {
        assert!(public_releases(&bad).is_err());
    }
    for (path, value) in [
        ("draft", json!(0)),
        ("prerelease", json!(1)),
        ("published_at", json!("2026-12-11")),
        ("assets/0/size", json!(true)),
        ("assets/0/label", json!(false)),
        ("assets/0/name", json!("../player.zip")),
    ] {
        let mut bad = valid.clone();
        *at(&mut bad, &format!("/{path}")) = value;
        assert!(public_releases(&json!([bad])).is_err());
    }
    let mut bad = valid;
    bad["assets"][0]["digest"] = json!("sha256:1234");
    assert!(public_releases(&json!([bad])).is_err());
}

#[test]
fn url_must_bind_the_exact_tag_and_file_even_after_decoding() {
    let mut file = asset("v1", "player.zip", "Windows");
    for bad in [
        "https://example.org/x",
        "https://github.com/boburning/pinch64/releases/download/v1/other.zip",
        "https://github.com/boburning/pinch64/releases/download/v1/%2e%2e/player.zip",
        "https://github.com/boburning/pinch64/releases/download/v1/player.zip?x=1",
        "https://github.com/boburning/pinch64/releases/download/v2/player.zip",
    ] {
        file["browser_download_url"] = json!(bad);
        assert!(public_releases(&json!([release("v1", false, vec![file.clone()])])).is_err());
    }
    file["name"] = json!("US player.zip");
    file["browser_download_url"] = json!(format!("{REPO}/releases/download/v1/US%20player.zip"));
    assert!(
        render(json!([release("v1", false, vec![file.clone()])]))
            .1
            .contains("US player.zip")
    );
    for (field, value) in [("state", json!("starter")), ("size", json!(0))] {
        let mut withdrawn = file.clone();
        withdrawn[field] = value;
        assert_eq!(
            render(json!([release("v1", false, vec![withdrawn])])).0,
            "Build from source"
        );
    }
}
