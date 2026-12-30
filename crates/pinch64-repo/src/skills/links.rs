// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
};

type Headings = BTreeSet<String>;

/// Plain ATX headings and explicit `<a id="…">` anchors in the local Markdown
/// profile. Fence lengths and duplicate headings matter for fragment
/// identifiers.
fn ids(source: &str) -> Headings {
    let mut seen = Headings::new();
    let mut fence = None;
    for line in source.lines() {
        let indent = line.bytes().take_while(|&b| b == b' ').count();
        if indent > 3 {
            continue;
        }
        let line = &line[indent..];
        let Some(first) = line.as_bytes().first().copied() else {
            continue;
        };
        let length = line.bytes().take_while(|&b| b == first).count();
        if let Some((marker, width)) = fence {
            if first == marker && length >= width && line[length..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if matches!(first, b'`' | b'~') && length >= 3 {
            fence = Some((first, length));
            continue;
        }
        if first != b'#' || length > 6 || !line[length..].starts_with([' ', '\t']) {
            // An explicit anchor outside a fence is a target too.
            for rest in line.split("<a id=\"").skip(1) {
                if let Some((id, _)) = rest.split_once('"') {
                    seen.insert(id.to_owned());
                }
            }
            continue;
        }
        let title = line[length..].trim();
        let plain = title.trim_end_matches('#');
        let text = if plain.ends_with(char::is_whitespace) {
            plain.trim_end()
        } else {
            title
        };
        let base = text
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '_' | ' ' | '-'))
            .collect::<String>()
            .replace(' ', "-");
        if !seen.insert(base.clone()) {
            let mut n = 1;
            while !seen.insert(format!("{base}-{n}")) {
                n += 1;
            }
        }
    }
    seen
}

/// The text outside fenced code, where a link is a reference and not an
/// example. The fence rule is the one `ids` applies to headings. A fence
/// left open would hide every link below it, so that is an error.
fn outside_fences(source: &str) -> Result<String> {
    let mut kept = String::with_capacity(source.len());
    let mut fence = None;
    for line in source.lines() {
        let indent = line.bytes().take_while(|&b| b == b' ').count();
        let text = &line[indent..];
        let first = text.as_bytes().first().copied().unwrap_or(0);
        let length = text.bytes().take_while(|&b| b == first).count();
        if let Some((marker, width)) = fence {
            if indent <= 3 && first == marker && length >= width && text[length..].trim().is_empty()
            {
                fence = None;
            }
            continue;
        }
        if indent <= 3 && matches!(first, b'`' | b'~') && length >= 3 {
            fence = Some((first, length));
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    ensure!(
        fence.is_none(),
        "Code fence left open at the end of the file"
    );
    Ok(kept)
}

/// Resolve a link against the folder of its source, one segment at a time.
/// The root and the source are canonical. On Windows such a path is verbatim
/// (`\\?\C:\…`), where `/` is not a separator and `..` is not the parent, so
/// the link is never joined whole. `None` means the link is absolute or
/// climbs above the root.
fn resolve(root: &Path, source: &Path, path: &str) -> Option<PathBuf> {
    if path.starts_with('/') {
        return None;
    }
    let mut target = source.parent()?.to_owned();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if !target.pop() || !target.starts_with(root) {
                    return None;
                }
            }
            name => {
                // On Windows a segment can hold `\` or a drive. Pushed whole
                // it would add several folders or replace the target.
                let mut parts = Path::new(name).components();
                let Some(Component::Normal(_)) = parts.next() else {
                    return None;
                };
                if parts.next().is_some() {
                    return None;
                }
                target.push(name);
            }
        }
    }
    Some(target)
}

/// Skills may link only to files. Guides may also name a folder.
pub(super) fn check(
    root: &Path,
    source: &Path,
    body: &str,
    headings: &mut BTreeMap<PathBuf, Headings>,
    folders: bool,
) -> Result<()> {
    let prose = outside_fences(body)?;
    for rest in prose.split("](").skip(1) {
        let Some((link, _)) = rest.split_once(')') else {
            continue;
        };
        if link.is_empty()
            || link.contains(char::is_whitespace)
            || link.starts_with("https://")
            || link.starts_with("http://")
            || link.starts_with("mailto:")
        {
            continue;
        }
        let (path, anchor) = link.split_once('#').unwrap_or((link, ""));
        let target = if path.is_empty() {
            source.to_owned()
        } else {
            resolve(root, source, path)
                .with_context(|| format!("Missing or external local reference {link}"))?
        };
        // Follow symlinks only now, so that one cannot lead out of the root.
        let target = target
            .canonicalize()
            .with_context(|| format!("Missing local reference {link}"))?;
        ensure!(
            target.starts_with(root)
                && (target.is_file() || folders && anchor.is_empty() && target.is_dir()),
            "Missing or external local reference {link}"
        );
        if !anchor.is_empty()
            && target
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("md"))
        {
            if !headings.contains_key(&target) {
                headings.insert(target.clone(), ids(&fs::read_to_string(&target)?));
            }
            ensure!(
                headings[&target].contains(anchor),
                "Missing local heading {link}"
            );
        }
    }
    Ok(())
}
