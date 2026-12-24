// SPDX-License-Identifier: GPL-3.0-or-later

//! Ask GitHub whether a newer release of Pinch64 is out. Nothing here runs
//! unless the player asks for it, and nothing is downloaded or installed.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const RELEASES: &str = "https://api.github.com/repos/boburning/pinch64/releases?per_page=10";
const TAGS: &str = "https://api.github.com/repos/boburning/pinch64/tags?per_page=100";
/// A release's own page is this and its tag.
const PAGE: &str = "https://github.com/boburning/pinch64/releases/tag/";
/// What tools/package/player.py calls its manifests.
const FORMAT: &str = "pinch64-player-candidate/";
const PATIENCE: Duration = Duration::from_secs(15);
/// Ten releases with their files and notes take about 300 KB.
const LARGEST: u64 = 4 << 20;

/// A release, in the order in which they come out. A stable one follows the
/// previews of its version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Release {
    version: [u32; 3],
    preview: Preview,
}

/// In order: a stable release comes after every preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Preview {
    Number(u32),
    Stable,
}

impl Release {
    /// From a tag such as `v0.1.0-preview.14` or `v0.1.0`, exactly as this
    /// project writes them.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let (version, preview) = match tag.strip_prefix('v')?.split_once("-preview.") {
            Some((version, number)) => (version, Preview::Number(number.parse().ok()?)),
            None => (tag.strip_prefix('v')?, Preview::Stable),
        };
        let mut numbers = version.split('.').map(|it| it.parse().ok());
        let version = [numbers.next()??, numbers.next()??, numbers.next()??];
        let release = Self { version, preview };
        // Another spelling, such as a leading zero or a fourth number, is not
        // a release of this project. The page's address comes from the tag.
        (release.tag() == tag).then_some(release)
    }

    fn tag(self) -> String {
        format!("v{}", self.name())
    }

    /// As the names of its downloads have it.
    pub fn name(self) -> String {
        let [major, minor, patch] = self.version;
        match self.preview {
            Preview::Number(number) => format!("{major}.{minor}.{patch}-preview.{number}"),
            Preview::Stable => format!("{major}.{minor}.{patch}"),
        }
    }

    pub fn page(self) -> String {
        format!("{PAGE}{}", self.tag())
    }
}

/// What GitHub said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub newest: Release,
    /// The release that this program comes from, if it is a published one.
    pub own: Option<Release>,
}

/// The commit of the package that this program is in. A build from source
/// has none.
pub fn commit(program: &Path) -> Option<String> {
    let folder = program.parent()?;
    // At the top of the Linux archive and of the AppImage.
    let top = if folder.ends_with("bin") {
        folder.parent()?
    } else {
        folder
    };
    let manifest = std::fs::read(top.join("MANIFEST.json")).ok()?;
    let manifest: Value = serde_json::from_slice(&manifest).ok()?;
    if !manifest["format"].as_str()?.starts_with(FORMAT) {
        return None;
    }
    let commit = manifest["commit"].as_str()?;
    let hash = commit.len() == 40 && commit.bytes().all(|it| it.is_ascii_hexdigit());
    hash.then(|| commit.to_owned())
}

/// Ask GitHub. `None` if it gave no usable answer.
pub fn check(commit: Option<&str>) -> Option<Found> {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .build();
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(PATIENCE))
        // GitHub wants a name. It says nothing about this computer.
        .user_agent("Pinch64")
        .tls_config(tls)
        .build()
        .new_agent();
    look(commit, |address| {
        let request = agent
            .get(address)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        let mut answer = request.call().ok()?;
        let body = answer.body_mut().with_config().limit(LARGEST);
        serde_json::from_slice(&body.read_to_vec().ok()?).ok()
    })
}

fn look(commit: Option<&str>, get: impl Fn(&str) -> Option<Value>) -> Option<Found> {
    let releases = get(RELEASES)?;
    let newest = releases
        .as_array()?
        .iter()
        .filter(|it| it["draft"] == false)
        .filter_map(|it| Release::from_tag(it["tag_name"].as_str()?))
        .max()?;
    let own = match commit {
        // Only a published build has a tag to look for.
        None => None,
        Some(commit) => get(TAGS)?
            .as_array()?
            .iter()
            .filter(|it| it["commit"]["sha"] == commit)
            .filter_map(|it| Release::from_tag(it["name"].as_str()?))
            .max(),
    };
    Some(Found { newest, own })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OLD: &str = "e30e12660e1003ffa4d5834b2ce6706ae72a1731";
    const NEW: &str = "9860cc41d8dd6c9c844c2221304207d0ac046aca";

    fn named(tag: &str) -> Release {
        Release::from_tag(tag).unwrap()
    }

    #[test]
    fn releases_follow_their_numbers_and_only_real_tags_count() {
        let order = [
            "v0.1.0-preview.2",
            "v0.1.0-preview.14",
            "v0.1.0",
            "v0.2.0-preview.1",
            "v0.10.0",
        ];
        assert!(order.map(named).is_sorted_by(|a, b| a < b));
        assert_eq!(named(order[1]).name(), "0.1.0-preview.14");
        assert_eq!(
            named(order[1]).page(),
            "https://github.com/boburning/pinch64/releases/tag/v0.1.0-preview.14"
        );
        for other in [
            "",
            "v",
            "0.1.0",
            "v0.1",
            "v0.1.0.1",
            "v0.1.0-preview.",
            "v0.1.0-preview.03",
            "v0.1.0-preview.+3",
            "v0.1.0-rc.1",
            "v0.1.0-preview.1/../../../elsewhere",
        ] {
            assert_eq!(Release::from_tag(other), None, "{other}");
        }
    }

    #[test]
    fn a_published_build_is_found_by_its_commit() {
        let answer = |address: &str| {
            Some(match address {
                RELEASES => json!([
                    {"tag_name": "v0.1.0-preview.15", "draft": true},
                    {"tag_name": "v0.1.0-preview.9", "draft": false},
                    {"tag_name": "v0.1.0-preview.14", "draft": false},
                    {"tag_name": "nightly", "draft": false},
                ]),
                TAGS => json!([
                    // Its release failed.
                    {"name": "v0.1.0-preview.15", "commit": {"sha": "f".repeat(40)}},
                    {"name": "v0.1.0-preview.14", "commit": {"sha": NEW}},
                    {"name": "v0.1.0-preview.13", "commit": {"sha": OLD}},
                ]),
                _ => unreachable!(),
            })
        };
        let newest = named("v0.1.0-preview.14");
        for (commit, own) in [
            (Some(OLD), Some("v0.1.0-preview.13")),
            (Some(NEW), Some("v0.1.0-preview.14")),
            (Some("0123456789012345678901234567890123456789"), None),
            (None, None),
        ] {
            let own = own.map(named);
            assert_eq!(look(commit, answer), Some(Found { newest, own }));
        }
    }

    #[test]
    fn an_answer_without_a_release_is_none() {
        for answer in [
            None,
            Some(json!([])),
            Some(json!({"message": "API rate limit exceeded"})),
            Some(json!([{"tag_name": "nightly", "draft": false}])),
        ] {
            assert_eq!(look(None, |_| answer.clone()), None);
        }
        // Not knowing the own release is no answer either.
        let releases = json!([{"tag_name": "v0.1.0-preview.14", "draft": false}]);
        let half = |address: &str| (address == RELEASES).then(|| releases.clone());
        assert_eq!(look(Some(OLD), half), None);
    }

    #[test]
    fn a_package_names_its_commit() {
        let root = tempfile::tempdir().unwrap();
        let write = |folder: &str, text: &str| {
            let folder = root.path().join(folder);
            std::fs::create_dir_all(folder.join("bin")).unwrap();
            std::fs::write(folder.join("MANIFEST.json"), text).unwrap();
            folder
        };
        let good = json!({"format": "pinch64-player-candidate/v1", "commit": OLD}).to_string();
        let package = write("package", &good);
        for program in ["pinch64.exe", "bin/pinch64"] {
            assert_eq!(commit(&package.join(program)).as_deref(), Some(OLD));
        }
        // Another program's folder, a damaged file and a build from source.
        let other = json!({"format": "other", "commit": OLD}).to_string();
        for (folder, text) in [
            ("other", other.as_str()),
            ("damaged", "{"),
            (
                "short",
                r#"{"format": "pinch64-player-candidate/v1", "commit": "e30e"}"#,
            ),
        ] {
            assert_eq!(commit(&write(folder, text).join("pinch64")), None);
        }
        assert_eq!(commit(&root.path().join("target/release/pinch64")), None);
    }
}
