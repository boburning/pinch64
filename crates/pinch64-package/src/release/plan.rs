// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    CONTRACT,
    history::{self, Publication, Tags},
    preview, version_numbers,
};
use anyhow::{Context, Result, bail, ensure};
use pinch64_ci::{GitHub, valid_sha};
use serde_json::Value;
use std::{fmt, fs, path::PathBuf};

/// A definitive refusal is distinct from an unfinished lookup. A scheduled run
/// may defer an incompatible revision. Manual callers must see the refusal.
#[derive(Debug)]
pub(super) struct Blocked(pub String);
impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Blocked {}

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(flatten)]
    request: Request,
    #[arg(long)]
    commit: String,
    /// Input from git ls-remote --tags (default: read published refs).
    #[arg(long)]
    tags: Option<PathBuf>,
    /// Input from gh api --paginate --slurp releases.
    #[arg(long)]
    releases: Option<PathBuf>,
    /// Cargo.toml from the selected commit.
    #[arg(long)]
    cargo_toml: Option<PathBuf>,
    /// Plain release-contract marker from the selected commit.
    #[arg(long)]
    release_tools: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct Request {
    #[arg(long)]
    pub event: String,
    #[arg(long = "ref")]
    pub git_ref: String,
    #[arg(long, default_value = "")]
    pub minimum: String,
    #[arg(long)]
    pub rebuild: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Build,
    Reuse,
    Defer,
}

#[derive(Debug)]
pub(super) struct Selection {
    pub tag: String,
    pub latest: String,
    pub decision: Decision,
}

impl Selection {
    pub fn report(&self) -> String {
        let reason = match self.decision {
            Decision::Build => "",
            Decision::Reuse => "reason=reuse\n",
            Decision::Defer => "reason=release-tools\n",
        };
        format!(
            "tag={}\nbuild={}\nlatest={}\n{reason}",
            self.tag,
            self.decision == Decision::Build,
            self.latest
        )
    }
}

impl Args {
    pub(super) fn read(self, api: &mut GitHub) -> Result<Selection> {
        ensure!(
            valid_sha(&self.commit),
            Blocked("expected a full commit id".into())
        );
        let cargo = fs::read_to_string(self.cargo_toml.unwrap_or_else(|| "Cargo.toml".into()))?;
        let mut tags = match self.tags {
            Some(path) => history::remote_tags(&fs::read_to_string(path)?)?,
            None => history::tags(api.deadline)?,
        };
        let pages: Vec<Value> = if self.request.event == "push" {
            Vec::new()
        } else if let Some(path) = self.releases {
            serde_json::from_slice(&fs::read(path)?)?
        } else {
            history::pages("releases?per_page=100", api.deadline)?
        };
        let marker = match self.release_tools {
            Some(path) => fs::read(path)?,
            None => CONTRACT.as_bytes().into(),
        };
        self.request
            .select(api, &self.commit, &cargo, &marker, &mut tags, &pages)
    }
}

fn workspace_version(cargo: &str) -> Result<String> {
    let manifest = toml::from_str::<toml::Table>(cargo)?;
    let version = manifest
        .get("workspace")
        .and_then(|v| v.get("package"))
        .and_then(|v| v.get("version"))
        .and_then(toml::Value::as_str)
        .filter(|v| version_numbers(v).is_some())
        .ok_or_else(|| Blocked("no plain workspace version in Cargo.toml".into()))?;
    Ok(version.into())
}

impl Request {
    pub fn select(
        &self,
        api: &mut GitHub,
        commit: &str,
        cargo: &str,
        marker: &[u8],
        tags: &mut Tags,
        pages: &[Value],
    ) -> Result<Selection> {
        let version = workspace_version(cargo)?;
        let shipped = if self.event == "push" {
            Vec::new()
        } else {
            history::published(pages, tags)?
        };
        self.choose(
            commit,
            &version,
            marker,
            tags,
            &shipped,
            |source, minimum| history::contains(api, source, minimum),
        )
    }

    fn choose(
        &self,
        commit: &str,
        version: &str,
        marker: &[u8],
        tags: &Tags,
        shipped: &[Publication],
        mut contains: impl FnMut(&str, &str) -> Result<bool>,
    ) -> Result<Selection> {
        ensure!(
            valid_sha(commit),
            Blocked(format!("not a full commit id: {commit}"))
        );
        let prefix = format!("v{version}-preview.");
        let reference = &self.git_ref;
        let tag = if self.event == "push" {
            let tag = reference.strip_prefix("refs/tags/").unwrap_or_default();
            ensure!(
                tag.starts_with(&prefix) && preview(tag).is_some(),
                Blocked(format!(
                    "a pushed release tag must be v{version}-preview.<n>, got {reference}"
                ))
            );
            tag.to_string()
        } else {
            ensure!(
                matches!(self.event.as_str(), "schedule" | "workflow_dispatch")
                    && reference == "refs/heads/main",
                Blocked("release previews only from main".into())
            );
            let minimum = if self.minimum.is_empty() {
                commit
            } else {
                ensure!(
                    valid_sha(&self.minimum) && contains("main", &self.minimum)?,
                    Blocked("minimum must be a full commit SHA on main".into())
                );
                &self.minimum
            };
            if !self.rebuild {
                for release in shipped {
                    if contains(&release.source, minimum)? && contains("main", &release.source)? {
                        return Ok(Selection {
                            tag: release.tag.clone(),
                            latest: release.source.clone(),
                            decision: Decision::Reuse,
                        });
                    }
                }
            }
            if !self.minimum.is_empty() && !contains(commit, minimum)? {
                bail!(Blocked(format!(
                    "no qualified candidate includes {minimum}, newest Required success is {commit}"
                )));
            }
            for release in shipped {
                ensure!(
                    contains(commit, &release.source)?,
                    Blocked("selected commit would regress the published preview".into())
                );
            }
            let last = tags
                .keys()
                .filter(|tag| tag.starts_with(&prefix))
                .filter_map(|tag| preview(tag).map(|(_, n)| n))
                .max()
                .unwrap_or(0);
            format!(
                "{prefix}{}",
                last.checked_add(1).context("preview number overflow")?
            )
        };
        let decision = if marker == CONTRACT.as_bytes() {
            Decision::Build
        } else if self.event == "schedule" {
            Decision::Defer
        } else {
            bail!(Blocked(format!(
                "selected commit lacks release-tool contract {}. Wait for Required on a compatible main commit",
                CONTRACT.trim()
            )))
        };
        Ok(Selection {
            tag,
            latest: shipped
                .first()
                .map(|s| s.source.clone())
                .unwrap_or_default(),
            decision,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const MARKER: &[u8] = b"pinch64-release/v5\n";

    fn request() -> Request {
        Request {
            event: "schedule".into(),
            git_ref: "refs/heads/main".into(),
            minimum: String::new(),
            rebuild: false,
        }
    }
    fn publication(source: &str, number: u32) -> Publication {
        Publication {
            tag: format!("v0.1.0-preview.{number}"),
            source: source.into(),
            url: String::new(),
            publisher: None,
            assets: Default::default(),
        }
    }
    fn contains(source: &str, minimum: &str) -> Result<bool> {
        Ok(matches!((source, minimum), ("main", A | B) | (B, A)) || source == minimum)
    }

    #[test]
    fn chooses_only_plain_workspace_versions_and_peels_annotated_tags() -> Result<()> {
        assert_eq!(
            workspace_version("[workspace.package]\nversion='1.0.0'\n")?,
            "1.0.0"
        );
        for invalid in [
            "[package]\nversion='1.2.0'",
            "[workspace.package]\nversion='0.1.0-rc.1'",
        ] {
            assert!(workspace_version(invalid).is_err());
        }
        for lines in [[(A, "^{}"), (B, "")], [(B, ""), (A, "^{}")]] {
            let listing = lines
                .iter()
                .map(|(id, suffix)| format!("{id}\trefs/tags/one{suffix}\n"))
                .collect::<String>();
            assert_eq!(history::remote_tags(&listing)?["one"], A);
        }
        Ok(())
    }

    #[test]
    fn numbering_reserves_orphans_drafts_and_the_first_free_number_after_the_highest() -> Result<()>
    {
        let request = request();
        let mut tags = Tags::new();
        assert_eq!(
            request
                .choose(A, "0.1.0", MARKER, &tags, &[], contains)?
                .tag,
            "v0.1.0-preview.1"
        );
        for name in [
            "v0.1.0-preview.1",
            "v0.1.0-preview.10",
            "v0.1.0-preview.2",
            "v0.1.0-preview.011",
            "nightly",
            "v0.2.0-preview.40",
        ] {
            tags.insert(name.into(), B.into());
        }
        let pages = serde_json::json!([{"tag_name":"v0.1.0-preview.11","draft":true}]);
        history::published(&[pages], &mut tags)?;
        assert_eq!(
            request
                .choose(A, "0.1.0", MARKER, &tags, &[], contains)?
                .tag,
            "v0.1.0-preview.12"
        );
        Ok(())
    }

    #[test]
    fn recheck_reuses_only_complete_qualified_descendants_and_prevents_rollback() -> Result<()> {
        let mut request = request();
        let releases = [publication(A, 3), publication(B, 2)];
        let tags = Tags::from([(releases[0].tag.clone(), A.into())]);
        assert_eq!(
            request
                .choose(B, "0.1.0", MARKER, &tags, &[], contains)?
                .tag,
            "v0.1.0-preview.4"
        );
        let reuse = request.choose(B, "0.1.0", MARKER, &tags, &releases, contains)?;
        assert_eq!(reuse.tag, releases[1].tag);
        assert_eq!(reuse.decision, Decision::Reuse);
        request.rebuild = true;
        assert_eq!(
            request
                .choose(B, "0.1.0", MARKER, &tags, &releases, contains)?
                .decision,
            Decision::Build
        );
        assert!(
            request
                .choose(A, "0.1.0", MARKER, &tags, &releases, contains)
                .is_err()
        );
        let detached =
            |source: &str, minimum: &str| Ok(matches!((source, minimum), (B, A) | ("main", A)));
        request.rebuild = false;
        assert!(
            request
                .choose(A, "0.1.0", MARKER, &tags, &releases[1..], detached)
                .is_err()
        );
        request.minimum = A.into();
        assert_eq!(
            request
                .choose(B, "0.1.0", MARKER, &tags, &[], contains)?
                .decision,
            Decision::Build
        );
        for invalid in ["main", "cccccccccccccccccccccccccccccccccccccccc", B] {
            request.minimum = invalid.into();
            assert!(
                request
                    .choose(A, "0.1.0", MARKER, &tags, &[], contains)
                    .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn pushed_tags_must_match_workspace_and_scheduled_skips_require_exact_markers() -> Result<()> {
        let mut request = request();
        let test = |req: &Request, marker: &[u8]| {
            req.choose(A, "0.1.0", marker, &Tags::new(), &[], contains)
        };
        for marker in [
            b"".as_slice(),
            b"pinch64-release/v4\n",
            b"pinch64-release/v5\npinch64-release/v5\n",
            b"# pinch64-release/v5\n",
        ] {
            assert_eq!(test(&request, marker)?.decision, Decision::Defer);
            let manual = Request {
                event: "workflow_dispatch".into(),
                ..self::request()
            };
            assert!(test(&manual, marker).unwrap_err().is::<Blocked>());
            assert_eq!(test(&manual, MARKER)?.decision, Decision::Build);
        }
        request.git_ref = "refs/heads/test".into();
        assert!(test(&request, MARKER).is_err());
        request.event = "push".into();
        for bad in [
            "refs/heads/main",
            "refs/tags/v0.1.0",
            "refs/tags/vtest",
            "refs/tags/v0.2.0-preview.4",
            "refs/tags/v0.1.0-preview.0",
            "refs/tags/v0.1.0-preview.01",
        ] {
            request.git_ref = bad.to_string();
            assert!(test(&request, MARKER).is_err());
        }
        request.git_ref = "refs/tags/v0.1.0-preview.4".into();
        assert_eq!(test(&request, MARKER)?.tag, "v0.1.0-preview.4");
        Ok(())
    }
}
