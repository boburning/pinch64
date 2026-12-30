// SPDX-License-Identifier: GPL-3.0-or-later

//! Build the navigation and package choices from the same checked, public
//! release metadata. A name or suffix cannot approve a download.

use crate::html::{count, escape, link};
use crate::source::{REPO, https_url, sequence, text, timestamp};
use anyhow::{Context, Result, ensure};
use percent_encoding::percent_decode_str;
use pinch64_artifacts::lower_hex;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::LazyLock;
use time::OffsetDateTime;

const APPROVAL: &str = "Pinch64 package:";

#[derive(Serialize)]
pub struct Release<'a> {
    pub tag: &'a str,
    name: &'a str,
    prerelease: bool,
    published_at: &'a str,
    #[serde(skip)]
    published: OffsetDateTime,
    url: &'a str,
    packages: Vec<Package<'a>>,
}

#[derive(Serialize)]
struct Package<'a> {
    name: &'a str,
    label: &'a str,
    url: &'a str,
    size: u64,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<&'a str>,
}

fn release_url<'a>(value: &'a Value, tail: &str) -> Result<&'a str> {
    let raw = https_url(value, "release URL")?;
    // Inspect the original path, not a browser-normalized URL. Escaped dots
    // and path separators must not turn another object into this one.
    let path = raw
        .strip_prefix("https://github.com/")
        .context("expected a github.com release URL")?;
    let decoded = percent_decode_str(path).decode_utf8()?;
    ensure!(
        !path.contains(['?', '#'])
            && decoded == format!("boburning/pinch64/releases/{tail}")
            && !decoded.split('/').any(|part| matches!(part, "." | ".."))
            && !decoded.chars().any(|c| c == '\\' || c.is_ascii_control()),
        "URL must identify this repository's release or asset"
    );
    Ok(raw)
}

fn package_kind(label: &str, name: &str) -> Option<&'static str> {
    static AUXILIARY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?:^|[^a-z0-9])(?:sources?|symbols?|checksums?|sha256(?:sums?)?|sbom|logs?)(?:$|[^a-z0-9])").unwrap()
    });
    let filename = name.to_ascii_lowercase();
    let description = format!("{} {filename}", label.to_ascii_lowercase());
    if AUXILIARY.is_match(&description)
        || [
            "type2-runtime-",
            "fuse-",
            "squashfuse-",
            "musl-",
            "alpine-musl-",
            "zstd-",
        ]
        .iter()
        .any(|prefix| filename.starts_with(prefix))
    {
        return None;
    }
    Some(
        if description.contains("libretro") || description.contains("retroarch") {
            "core"
        } else if filename.ends_with(".zip") && description.contains("windows") {
            "windows"
        } else if filename.ends_with(".appimage") {
            "appimage"
        } else if description.contains("linux")
            && [".tar.gz", ".tar.xz", ".tar.zst"]
                .iter()
                .any(|s| filename.ends_with(s))
        {
            "archive"
        } else {
            "other"
        },
    )
}

fn optional(value: &Value) -> Result<Option<&str>> {
    ensure!(
        value.is_null() || value.is_string(),
        "expected string or null"
    );
    Ok(value.as_str())
}

fn packages<'a>(assets: &'a Value, tag: &str) -> Result<Vec<Package<'a>>> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for asset in sequence(assets, "assets")? {
        ensure!(asset.is_object(), "asset must be an object");
        let Some(label) = optional(&asset["label"])?.and_then(|v| v.strip_prefix(APPROVAL)) else {
            continue;
        };
        let label = label.trim();
        ensure!(!label.is_empty(), "empty package label");
        let name = text(&asset["name"], "asset.name")?;
        ensure!(
            seen.insert(name) && !name.contains(['/', '\\']) && !matches!(name, "." | ".."),
            "invalid or duplicate package filename: {name}"
        );
        let Some(kind) = package_kind(label, name) else {
            continue;
        };
        let size = asset["size"]
            .as_u64()
            .context("asset.size must be a nonnegative integer")?;
        let state = text(&asset["state"], "asset.state")?;
        let url = release_url(
            &asset["browser_download_url"],
            &format!("download/{tag}/{name}"),
        )?;
        if state == "uploaded" && size > 0 {
            let sha256 = optional(&asset["digest"])
                .context("asset.digest")?
                .map(|value| {
                    value
                        .strip_prefix("sha256:")
                        .filter(|s| s.len() == 64 && lower_hex(s))
                        .context("asset.digest must be a SHA-256 digest")
                })
                .transpose()?;
            result.push(Package {
                name,
                label,
                url,
                size,
                kind,
                sha256,
            });
        }
    }
    Ok(result)
}

/// A successful empty snapshot is one empty array. Never turn an empty,
/// truncated or failed fetch into an empty downloads page.
pub fn release_pages(bytes: &[u8]) -> Result<Value> {
    let pages = pinch64_artifacts::parse_json_stream(bytes)?;
    ensure!(!pages.is_empty(), "release snapshot contains no pages");
    let mut all = Vec::new();
    for page in pages {
        let Value::Array(mut releases) = page else {
            anyhow::bail!("expected a JSON array on every release page");
        };
        all.append(&mut releases);
    }
    Ok(Value::Array(all))
}

pub fn public_releases(snapshot: &Value) -> Result<Vec<Release<'_>>> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for release in sequence(snapshot, "release snapshot")? {
        if release["draft"]
            .as_bool()
            .context("draft must be a boolean")?
        {
            continue;
        }
        let prerelease = release["prerelease"]
            .as_bool()
            .context("prerelease must be a boolean")?;
        let tag = text(&release["tag_name"], "tag_name")?;
        ensure!(seen.insert(tag), "duplicate public release tag: {tag}");
        let name = optional(&release["name"])?
            .filter(|name| !name.is_empty())
            .unwrap_or(tag);
        let published_at = text(&release["published_at"], "published_at")?;
        let published = timestamp(published_at)?;
        let url = release_url(&release["html_url"], &format!("tag/{tag}"))?;
        let packages = packages(&release["assets"], tag)?;
        result.push(Release {
            tag,
            name,
            prerelease,
            published_at,
            published,
            url,
            packages,
        });
    }
    result.sort_by(|a, b| (b.published, b.tag).cmp(&(a.published, a.tag)));
    Ok(result)
}

fn package_list(packages: &[&Package], primary: bool) -> String {
    let mut output = vec![r#"<ul class="download-assets">"#.to_owned()];
    let css = if primary {
        "button"
    } else {
        "button secondary"
    };
    for package in packages {
        let size = if package.size >= 1 << 20 {
            format!("{:.1} MiB", package.size as f64 / 1048576.0)
        } else {
            format!("{} bytes", count(package.size))
        };
        output.push(format!("<li>{}", link(package.url, package.label, css)));
        output.push(format!(
            "<span class=\"asset-meta\">{size}</span><details class=\"download-file\">\
            <summary>File details</summary>"
        ));
        output.push(format!(
            r#"<span class="asset-meta"><code>{}</code></span>"#,
            escape(package.name)
        ));
        if let Some(sha) = package.sha256 {
            output.push(format!(
                r#"<span class="asset-meta">SHA-256 <code>{sha}</code></span>"#
            ));
        }
        output.push("</details></li>".into());
    }
    output.push("</ul>".into());
    output.join("\n")
}

fn standalone(packages: &[Package]) -> bool {
    packages
        .iter()
        .any(|package| matches!(package.kind, "windows" | "appimage" | "archive"))
}

fn choices(packages: &[Package]) -> String {
    let group = |kind: &str| {
        packages
            .iter()
            .filter(|p| p.kind == kind)
            .collect::<Vec<_>>()
    };
    let mut output = Vec::new();
    if standalone(packages) {
        let (windows, appimage, archive) = (group("windows"), group("appimage"), group("archive"));
        output.push(
            "<h4>Standalone player</h4><p>Download one package for your operating system.</p>"
                .into(),
        );
        output.push(r#"<div class="download-platforms"><section class="download-platform"><h5>Windows</h5>"#.into());
        if windows.is_empty() {
            output.push(r#"<p class="download-unavailable">No Windows player package is listed for this release.</p>"#.into());
        } else {
            output.push(package_list(&windows, true));
            output.push("<p class=\"download-hint\">Extract the whole ZIP into a new folder, then double-click \
                <code>pinch64.exe</code>.</p>".into());
        }
        output.push(r#"</section><section class="download-platform"><h5>Linux</h5>"#.into());
        if !appimage.is_empty() {
            output.push(package_list(&appimage, true));
            output.push("<p class=\"download-hint\">Recommended. Allow the file to run as a program in its \
                properties, then double-click it. It needs a system that allows FUSE mounts.</p>".into());
        } else if !archive.is_empty() {
            output.push(r#"<p class="download-unavailable">No Linux AppImage is listed for this release.</p>"#.into());
        } else {
            output.push(r#"<p class="download-unavailable">No Linux player package is listed for this release.</p>"#.into());
        }
        if !archive.is_empty() {
            output.push("<div class=\"download-fallback\">\
                <p>Without FUSE: extract the archive into a new folder and run <code>./bin/pinch64</code> there.</p>".into());
            output.push(package_list(&archive, false));
            output.push("</div>".into());
        }
        output.push("</section></div>".into());
    } else {
        output.push(r#"<p class="download-unavailable">No standalone player packages are listed for this release.</p>"#.into());
    }
    let cores = group("core");
    if !cores.is_empty() {
        output.push(
            r#"<section class="download-cores"><h4>RetroArch and other libretro frontends</h4>"#
                .into(),
        );
        output.push(
            "<p>Choose the core for your operating system. It runs inside a libretro frontend.</p>"
                .into(),
        );
        output.push(package_list(&cores, false));
        output.push("</section>".into());
    }
    let other = group("other");
    if !other.is_empty() {
        output.push(r#"<section class="download-other"><h4>Other approved packages</h4>"#.into());
        output.push(package_list(&other, false));
        output.push("</section>".into());
    }
    output.join("\n")
}

pub fn render_downloads(releases: &[Release]) -> (&'static str, String) {
    let mut output = Vec::new();
    let mut action = "Build from source";
    for (preview, title) in [(false, "Stable"), (true, "Preview")] {
        let channel = || {
            releases
                .iter()
                .filter(|r| r.prerelease == preview && r.tag.starts_with('v'))
        };
        let Some(selected) = channel().find(|r| !r.packages.is_empty()) else {
            continue;
        };
        if output.is_empty() {
            action = if preview {
                "View preview"
            } else {
                "View downloads"
            };
        }
        output.push(format!(
            r#"<article class="download-channel"><h3>{title}</h3>"#
        ));
        let latest = channel().next().unwrap();
        let tag = escape(selected.tag);
        if latest.tag != selected.tag {
            output.push(format!("<p class=\"release-followup\">Newer release {} has no listed application packages. These \
                downloads belong to {tag}.</p>",link(latest.url,latest.tag,"")));
        }
        let notes = link(
            selected.url,
            &format!("Release notes for {}", selected.name),
            "",
        );
        output.push(format!(r#"<p class="release-title">{notes}</p>"#));
        output.push(format!(
            r#"<p class="release-meta">{tag} · Published <time datetime="{}">{}</time></p>"#,
            escape(selected.published_at),
            selected.published.date()
        ));
        if standalone(&selected.packages) {
            let guide = link(
                &format!("{REPO}/blob/{}/tools/package/PLAYER.md", selected.tag),
                "player guide for this version",
                "",
            );
            output.push(format!(
                "<p>New here, or updating? The {guide} covers setup, keys and saves.</p>"
            ));
        }
        output.push("<p>Check the release notes for requirements, limitations, source archives and checksums.</p>".into());
        output.push(choices(&selected.packages));
        output.push("</article>".into());
    }
    let build = format!("{REPO}/blob/main/tools/package/README.md#build-the-desktop-player");
    if output.is_empty() {
        let message = if releases.is_empty() {
            "No public releases have been published."
        } else {
            "No application downloads are listed."
        };
        let button = link(&build, "Build the desktop player", "button");
        return (
            action,
            format!(
                r#"<div class="download-empty"><p>{message} The build guide covers setup and requirements.</p>{button}</div>"#
            ),
        );
    }
    output.push(format!(
        "<p>{}</p>",
        link(&build, "Desktop build instructions", "")
    ));
    (action, output.join("\n"))
}
