// SPDX-License-Identifier: GPL-3.0-or-later
//! Only complete, ancestral application previews delimit an interval. A first
//! preview describes one revision, never the project's entire history.

use super::{history, inventory, preview};
use crate::inputs::field;
use anyhow::{Context, Result, ensure};
use pinch64_ci::{WEB, valid_sha};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

const FORMAT: &str = "pinch64-release-changes/v1";

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Commit {
    sha: String,
    message: String,
}

impl Commit {
    fn read(value: &Value) -> Result<Self> {
        Ok(Self {
            sha: field(value, "sha")?.into(),
            message: field(&value["commit"], "message")?.into(),
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Changes {
    format: String,
    tag: String,
    commit: String,
    previous: Option<String>,
    previous_commit: Option<String>,
    commits: Vec<Commit>,
}

impl Changes {
    pub fn collect(tag: &str, commit: &str) -> Result<Self> {
        ensure!(
            preview(tag).is_some() && valid_sha(commit),
            "expected preview tag and full revision"
        );
        let candidates = history::all(None)?.into_iter().map(|p| (p.tag, p.source));
        Self::read(tag, commit, candidates, |endpoint| {
            history::pages(endpoint, None)
        })
    }

    fn read(
        tag: &str,
        commit: &str,
        candidates: impl IntoIterator<Item = (String, String)>,
        mut pages: impl FnMut(&str) -> Result<Vec<Value>>,
    ) -> Result<Self> {
        let mut changes = Self {
            format: FORMAT.into(),
            tag: tag.into(),
            commit: commit.into(),
            previous: None,
            previous_commit: None,
            commits: Vec::new(),
        };
        for (previous, base) in candidates {
            if previous == tag {
                continue;
            }
            let comparison = pages(&format!("compare/{base}...{commit}?per_page=100"))?;
            let first = comparison.first().context("empty release comparison")?;
            match field(first, "status")? {
                "behind" | "diverged" => continue,
                "ahead" | "identical" => (),
                _ => anyhow::bail!("unexpected release comparison status"),
            }
            let count = first["total_commits"]
                .as_u64()
                .context("missing comparison size")?;
            for page in &comparison {
                ensure!(
                    page["status"] == first["status"]
                        && page["base_commit"]["sha"] == base
                        && page["total_commits"] == count,
                    "inconsistent release comparison"
                );
                let rows = page["commits"]
                    .as_array()
                    .context("missing release change list")?;
                for row in rows {
                    changes.commits.push(Commit::read(row)?);
                }
            }
            ensure!(
                changes.commits.len() as u64 == count,
                "incomplete release comparison"
            );
            changes.previous = Some(previous);
            changes.previous_commit = Some(base);
            break;
        }
        if changes.previous.is_none() {
            // A single commit can itself be paginated when many files changed.
            for row in pages(&format!("commits/{commit}"))? {
                let entry = Commit::read(&row)?;
                if let Some(first) = changes.commits.first() {
                    ensure!(
                        first == &entry,
                        "first-preview commit changed between pages"
                    );
                } else {
                    changes.commits.push(entry);
                }
            }
        }
        changes.check(tag, commit)?;
        Ok(changes)
    }

    pub fn check(&self, tag: &str, commit: &str) -> Result<()> {
        ensure!(
            self.format == FORMAT
                && self.tag == tag
                && preview(tag).is_some()
                && self.commit == commit
                && valid_sha(commit),
            "release changes do not match tag and commit"
        );
        match (&self.previous, &self.previous_commit) {
            (None, None) => ensure!(
                self.commits.len() == 1,
                "expected only the first-preview commit"
            ),
            (Some(previous), Some(base))
                if preview(previous).is_some() && previous != tag && valid_sha(base) =>
            {
                ensure!(
                    self.commits.is_empty() == (base == commit),
                    "invalid rebuild interval"
                );
            }
            _ => anyhow::bail!("invalid previous application preview"),
        }
        let mut seen = HashSet::new();
        for row in &self.commits {
            ensure!(
                valid_sha(&row.sha)
                    && seen.insert(row.sha.as_str())
                    && !row.message.trim().is_empty(),
                "invalid or duplicate release change"
            );
        }
        ensure!(
            seen.is_empty() || seen.contains(commit),
            "release change list does not reach the built commit"
        );
        Ok(())
    }

    fn sections(&self) -> (String, String) {
        let commit = &self.commit;
        let (intro, comparison) = match (&self.previous, &self.previous_commit) {
            (Some(previous), Some(base)) => (
                format!("Changes since [{previous}]({WEB}/releases/tag/{previous})."),
                format!("[Full change comparison]({WEB}/compare/{base}...{commit})"),
            ),
            _ => (
                "First application preview. The build revision is listed below.".to_owned(),
                format!("[Build source]({WEB}/tree/{commit})"),
            ),
        };
        if self.commits.is_empty() {
            return (
                format!(
                    "{intro}\n\nNo source changes. This preview rebuilds the same commit.\n\n{comparison}"
                ),
                String::new(),
            );
        }
        let mut highlights = Vec::new();
        let mut subjects = Vec::new();
        const PREFIX: &str = "Release-note: ";
        for row in &self.commits {
            let sha = &row.sha;
            let entry = |text: &str| {
                format!(
                    "- {} ([{}]({WEB}/commit/{sha}))",
                    markdown(text),
                    &sha[..12]
                )
            };
            let mut lines = row.message.lines().peekable();
            subjects.push(entry(lines.peek().unwrap_or(&"")));
            while let Some(line) = lines.next() {
                if let Some(note) = line.strip_prefix(PREFIX) {
                    let mut words: Vec<_> = note.split_whitespace().collect();
                    while let Some(next) =
                        lines.next_if(|s| !s.trim().is_empty() && !s.starts_with(PREFIX))
                    {
                        words.extend(next.split_whitespace());
                    }
                    if !words.is_empty() && !nothing_for_players(&words) {
                        highlights.push(entry(&words.join(" ")));
                    }
                }
            }
        }
        let tail = |count| subjects[subjects.len().saturating_sub(count)..].join("\n");
        // Never elide a reviewed upgrade warning. Only ordinary subjects are capped.
        let summary = if !highlights.is_empty() {
            let notes = highlights.join("\n");
            if self.commits.len() > 1 {
                format!(
                    "These notes describe individual commits. A change that keeps save states working \
                     can ship alongside one that breaks them. Before updating, read the \
                     [player upgrade guide]({WEB}/blob/{commit}/tools/package/PLAYER.md#coming-from-an-older-version) \
                     or the [RetroArch instructions]({WEB}/blob/{commit}/crates/pinch64-libretro/README.md#install-the-cartridge-core-in-retroarch).\n\n{notes}"
                )
            } else {
                notes
            }
        } else if subjects.len() > 6 {
            format!(
                "{}\n\n{} more entries are available in the full comparison.",
                tail(6),
                subjects.len() - 6
            )
        } else {
            tail(6)
        };
        let mut expanded = tail(30);
        if subjects.len() > 30 {
            expanded = format!(
                "Showing the last 30 of {} commits. See the full comparison.\n\n{expanded}",
                subjects.len()
            );
        }
        (format!("{intro}\n\n{summary}\n\n{comparison}"), expanded)
    }

    pub fn notes(&self, slint: &str) -> Result<String> {
        let tag = &self.tag;
        let names = inventory(tag)?;
        let get = |i: usize| {
            let name = &names[i];
            format!("[\x60{name}\x60]({WEB}/releases/download/{tag}/{name})")
        };
        let (summary, expanded) = self.sections();
        Ok(format!(
            include_str!("notes.md.in"),
            v = &tag[1..],
            web = WEB,
            commit = self.commit,
            c12 = &self.commit[..12],
            slint = slint,
            summary = summary,
            expanded = expanded,
            windows = get(0),
            tar = get(1),
            windows_core = get(2),
            linux_core = get(3),
            source = get(4),
            image = get(5),
            runtime_source = get(6),
            symbols = get(7),
            checksums = get(8),
        ))
    }
}

/// A change with nothing for players should leave the line out. Merged
/// commits that say "none" or "n/a" instead cannot be rewritten (#2550), so
/// that one word is no highlight and must not hide the commit subjects.
fn nothing_for_players(words: &[&str]) -> bool {
    let [word] = words else {
        return false;
    };
    let word = word.strip_suffix('.').unwrap_or(word);
    word.eq_ignore_ascii_case("none") || word.eq_ignore_ascii_case("n/a")
}

// Commit text is never trusted Markdown or HTML.
fn markdown(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            c if "\\\x60*_{}[]()#!|".contains(c) => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TAG: &str = "v0.1.0-preview.5";
    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn interval(pages: &[Value]) -> Result<Changes> {
        Changes::read(
            TAG,
            A,
            [TAG, "v0.1.0-preview.8", "v0.1.0-preview.2"].map(|t| (t.into(), B.into())),
            {
                let mut i = 0;
                move |_| {
                    i += 1;
                    Ok(if i == 1 {
                        vec![json!({"status":"diverged"})]
                    } else {
                        pages.to_vec()
                    })
                }
            },
        )
    }

    #[test]
    fn uses_every_page_of_newest_ancestral_interval() {
        let page = |sha: &str| {
            json!({"status":"ahead","base_commit":{"sha":B},"total_commits":2,
            "commits":[{"sha":sha,"commit":{"message":"Subject"}}]})
        };
        let first = page(&"c".repeat(40));
        let last = page(A);
        let result = interval(&[first.clone(), last.clone()]).unwrap();
        assert_eq!(result.previous.as_deref(), Some("v0.1.0-preview.2"));
        assert_eq!(result.commits.len(), 2);
        assert!(interval(std::slice::from_ref(&first)).is_err());
        assert!(interval(&[last.clone(), last.clone()]).is_err());
        let mut changed = last;
        changed["total_commits"] = json!(3);
        assert!(interval(&[first, changed]).is_err());
    }

    #[test]
    fn first_preview_and_rebuild_carry_fixed_recovery_advice() {
        let row = json!({"sha":A,"commit":{"message":"Launch"}});
        let mut changes =
            Changes::read(TAG, A, [], |_| Ok(vec![row.clone(), row.clone()])).unwrap();
        for kind in ["First application preview", "No source changes"] {
            changes.check(TAG, A).unwrap();
            let text = changes.notes("1.19.1").unwrap();
            let intro = text.split_once("### What changed").unwrap().0;
            assert!(text.contains(kind));
            for advice in [
                "Save in the game",
                "may not load",
                "ordinary in-game saves",
                "emulator stopped",
                "old player or core",
                "entire profile",
                "RetroArch save and state folders",
                "try the update on a copy",
            ] {
                assert!(intro.contains(advice));
            }
            for name in inventory(TAG).unwrap() {
                assert!(text.contains(&format!("/download/{TAG}/{name})")));
            }
            changes.previous = Some("v0.1.0-preview.1".into());
            changes.previous_commit = Some(A.into());
            changes.commits.clear();
        }
    }

    fn noted(notes: &[&str]) -> Changes {
        let rows: Vec<_> = notes
            .iter()
            .enumerate()
            .map(|(n, note)| {
                let sha = if n + 1 == notes.len() {
                    A.to_owned()
                } else {
                    format!("{:040x}", n + 1)
                };
                let message = format!("Subject {n}\n\nDetails\n\nRelease-note: {note}\n\nRefs #1");
                json!({"sha":sha,"commit":{"message":message}})
            })
            .collect();
        interval(&[json!({"status":"ahead","base_commit":{"sha":B},
            "total_commits":rows.len(),"commits":rows})])
        .unwrap()
    }

    #[test]
    fn a_single_highlight_cannot_speak_for_other_changes_in_the_upgrade() {
        // A layout change without a highlight, then a compatible timing change.
        let changes = noted(&["none", "Player save states still load."]);
        let text = changes.notes("1.19.1").unwrap();
        let summary = text.split_once("### What changed").unwrap().1;
        let (before, _) = summary
            .split_once("- Player save states still load.")
            .unwrap();
        assert!(before.contains("individual commits"), "{before}");
        for path in [
            "tools/package/PLAYER.md#coming-from-an-older-version",
            "crates/pinch64-libretro/README.md#install-the-cartridge-core-in-retroarch",
        ] {
            assert!(before.contains(&format!("{WEB}/blob/{A}/{path}")));
        }
    }

    #[test]
    fn a_note_that_only_says_none_is_no_highlight_and_keeps_the_subject_list() {
        let nothing = ["none", "None.", "NONE", "n/a", "N/A.", " none  "];
        let (summary, _) = noted(&nothing).sections();
        for n in 0..nothing.len() {
            assert!(summary.contains(&format!("- Subject {n} (")), "{summary}");
        }
        let lower = summary.to_lowercase();
        assert!(
            !lower.contains("- none") && !lower.contains("- n/a"),
            "{summary}"
        );
        assert!(!summary.contains("Details") && !summary.contains("Refs"));
    }

    #[test]
    fn a_real_highlight_beside_notes_that_say_none_is_the_only_highlight() {
        let (summary, expanded) =
            noted(&["none", "Old states cannot load.", "N/A", "none."]).sections();
        let bullets: Vec<_> = summary.lines().filter(|l| l.starts_with("- ")).collect();
        assert_eq!(bullets.len(), 1, "{summary}");
        assert!(bullets[0].starts_with("- Old states cannot load. ("));
        assert!(!summary.contains("Subject"));
        assert_eq!(expanded.matches("- Subject ").count(), 4);
        // More than the one word is a reviewed sentence and stays.
        let (summary, _) = noted(&["none", "None of the old states load."]).sections();
        assert!(summary.contains("- None of the old states load. ("));
    }

    #[test]
    fn no_reviewed_wrapped_line_is_cut_or_interpreted_as_markup() {
        let mut rows: Vec<_> = (1..32)
            .map(
                |n| json!({"sha":format!("{n:040x}"), "commit":{"message":format!("Subject {n}")}}),
            )
            .collect();
        rows.push(json!({"sha":A,"commit":{"message":"Update\n\nRelease-note: Old states\ncannot load.\nRelease-note: Open <games> [safely](link)\n\nRefs #1"}}));
        let mut result = interval(&[
            json!({"status":"ahead","base_commit":{"sha":B},"total_commits":32,"commits":rows}),
        ])
        .unwrap();
        let (summary, expanded) = result.sections();
        assert!(summary.contains("- Old states cannot load. ("));
        assert!(summary.contains("Open &lt;games&gt; \\[safely\\]\\(link\\)"));
        assert!(!summary.contains("Refs") && !summary.contains("Subject"));
        assert!(expanded.contains("Showing the last 30") && expanded.contains("Subject 31"));
        for row in &mut result.commits {
            row.message.push_str("\nRelease-note: Extra");
        }
        assert_eq!(result.sections().0.matches("- Extra (").count(), 32);
        for row in &mut result.commits {
            row.message = "Subject\n\nDetails".into();
        }
        let (summary, _) = result.sections();
        assert!(summary.contains("26 more entries") && !summary.contains("Details"));
    }
}
