// SPDX-License-Identifier: GPL-3.0-or-later

//! Player presentation. Render the overview, filtered edition answers and
//! full history from the same validated joins.

use crate::html::{escape, link, plural, series};
use crate::labels::{LABELS, Label, State, ending, kind, label, modified, preparation, saving};
use crate::records::{day, display, evidence_links, history, revision};
use crate::source::{Fields, REPO, fold, record_id, tested};
use crate::view::{Entry, Place, last_date};
use pinch64_artifacts::digest;
use serde_json::Value;
use std::collections::HashSet;
use time::Date;

const SPRITE: &str = include_str!("icons.svg");

fn icon(name: &str) -> String {
    let class = if name == "chevron" {
        "icon chevron"
    } else {
        "icon"
    };
    format!(
        r##"<svg class="{class}" aria-hidden="true" focusable="false"><use href="#icon-{name}"/></svg>"##
    )
}

fn state((text, symbol, tone): (&str, &str, &str), css: &str) -> String {
    format!(
        r#"<span class="{css}" data-tone="{tone}">{}<span>{}</span></span>"#,
        icon(symbol),
        escape(text)
    )
}

fn answer(value: State) -> String {
    state(value, "answer")
}

fn status(label: &Label) -> String {
    state((label.name, label.symbol, label.tone), "status")
}

fn players(players: &Value, max: Option<u64>) -> String {
    let unknown = |text: &str| state((text, "dashed", "unknown"), "answer");
    let good = |text: &str| state((text, "check", "good"), "answer");
    let checked = |text: &str| state((text, "person", "neutral"), "answer");
    if players.is_null() {
        return match max {
            None => answer(("No players to check", "minus", "neutral")),
            Some(1) => unknown("Players not checked"),
            Some(n) => unknown(&format!("0 of {n} players checked")),
        };
    }
    let n = players["checked"].as_u64().unwrap();
    match players["max"].as_u64() {
        _ if n == 0 => unknown("Players not checked"),
        Some(1) => good("Single player checked"),
        Some(limit) if n >= limit => good(&format!("All {limit} players checked")),
        Some(limit) => checked(&format!("{n} of {limit} players checked")),
        None => checked(&format!(
            "{n} player{} checked",
            if n == 1 { "" } else { "s" }
        )),
    }
}

fn mark(title: &str) -> String {
    let hue = u16::from_str_radix(&digest(fold(title).as_bytes())[..4], 16).unwrap() % 360;
    format!(
        "<svg class=\"game-mark\" viewBox=\"0 0 40 32\" aria-hidden=\"true\" focusable=\"false\" \
        style=\"--hue: {hue}\"><path class=\"cart-body\" d=\"M5 2.5h30A2.5 2.5 0 0 1 37.5 \
        5v19.5l-3 5h-29l-3-5V5A2.5 2.5 0 0 1 5 2.5Z\"/>\
        <rect class=\"cart-label\" x=\"9\" y=\"6.5\" width=\"22\" height=\"13\" rx=\"1.5\"/>\
        <path class=\"cart-grip\" d=\"M13 24.5h14\"/></svg>"
    )
}

fn check_date(last: Option<Date>, label: &str) -> String {
    match last {
        None if label == "Problem" => "Problem date unknown".to_owned(),
        None => "No dated check".to_owned(),
        Some(date) => format!(r#"{label} <time datetime="{date}">{}</time>"#, day(date)),
    }
}

fn check_label(code: &str) -> &'static str {
    if code == "known-problem" {
        "Problem"
    } else {
        "Checked"
    }
}

fn dated_build(checks: &[&Value], label: &str) -> String {
    let when = last_date(checks.iter().copied());
    let builds: HashSet<_> = checks
        .iter()
        .filter(|item| when.is_none() || tested(item).map(|v| v.date()) == when)
        .map(|item| item.s("build"))
        .collect();
    let mut result = check_date(when, label);
    if builds.len() == 1
        && let Some(commit) = builds.iter().next().and_then(|s| s.get(..8))
    {
        result.push_str(&format!(" · Build {commit}"));
    }
    result
}

fn supporting_check(place: &Place) -> String {
    let mut output = dated_build(&place.supporting, check_label(place.note.s("label")));
    let latest = last_date(place.checks.iter().copied());
    if latest.is_some() && latest != last_date(place.supporting.iter().copied()) {
        output.push_str(" · ");
        output.push_str(&dated_build(&place.checks, "Last check"));
    }
    output
}

fn render_status(entry: &Entry) -> String {
    let verdict = label(entry.game.s("label"));
    let mut headline = Vec::new();
    let mut others = String::new();
    for place in &entry.places {
        let other = label(place.note.s("label"));
        let title = entry.place_name(place);
        if other.code == verdict.code {
            headline.push(title);
        } else {
            others.push_str(&format!(r#"<span class="status status-other" data-tone="{}">{}<span>{} on {}</span></span>"#,
                other.tone,icon(other.symbol),escape(other.name),escape(&title)));
        }
    }
    let scope = if headline.is_empty() {
        String::new()
    } else {
        format!(" on {}", escape(&series(&headline)))
    };
    format!(
        r#"<span class="status" data-tone="{}">{}<span><strong>{}</strong>{scope}</span></span>{others}"#,
        verdict.tone,
        icon(verdict.symbol),
        escape(verdict.name)
    )
}

fn answers(game: &Value) -> [String; 3] {
    let state = |key: &str| game[key]["state"].as_str().unwrap_or("not-checked");
    [
        players(&game["players"], game["players_max"].as_u64()),
        answer(saving(state("saving")).unwrap()),
        answer(ending(state("ending")).unwrap()),
    ]
}

fn row(entry: &Entry) -> String {
    let game = &entry.game;
    let code = game.s("label");
    let absent = code == "not-tried";
    let kind = kind(game.s("kind")).unwrap_or("Recorded title");
    let meta = if let Some(name) = &entry.edition_label {
        format!("{kind} · {name}")
    } else {
        match &entry.revisions[..] {
            [] => kind.to_owned(),
            [rev] => format!("{kind} · {}", rev.s("edition")),
            editions => format!("{kind} · {} editions", editions.len()),
        }
    };
    let (verdict, when) = if absent {
        (status(label(code)), "No check recorded".to_owned())
    } else {
        (
            render_status(entry),
            check_date(entry.last_checked, check_label(code)),
        )
    };
    let mut seen = HashSet::new();
    let names = entry
        .places
        .iter()
        .map(|place| place.note.s("name"))
        .filter(|name| seen.insert(*name))
        .collect::<Vec<_>>()
        .join(", ");
    let scope = if names.is_empty() {
        String::new()
    } else {
        format!(
            r#"<span class="checked-platforms">{}</span>"#,
            escape(&names)
        )
    };
    let details = if entry.summarized() || absent {
        format!(
            r#"<span class="game-answers">{}</span>"#,
            answers(game).concat()
        )
    } else {
        String::new()
    };
    let keep = if entry.edition_label.is_some() {
        " data-keep"
    } else {
        ""
    };
    let title = game.s("title");
    format!(
        "{}<span class=\"game-name\"><h3 class=\"game-title\">{}</h3>\
        <span class=\"game-meta\"{keep}>{}</span></span><span class=\"game-status\">{verdict}\
        <span class=\"game-reason\">{}</span></span>{details}<span class=\"game-checked\">\
        <span class=\"checked-date\">{when}</span>{scope}</span>",
        mark(title),
        escape(title),
        escape(&meta),
        escape(game.s("summary"))
    )
}

fn body(entry: &Entry) -> String {
    let game = &entry.game;
    let links = evidence_links(entry);
    let basis = |record: &Value| {
        let citations = record
            .list("sources")
            .iter()
            .map(|id| links[id.as_str().unwrap()].as_str())
            .collect::<Vec<_>>()
            .join(", ");
        if citations.is_empty() {
            String::new()
        } else {
            format!(r#"<p class="basis">Evidence · {citations}</p>"#)
        }
    };
    let mut output = String::new();
    if entry.summarized() {
        output.push_str(&format!("<h4 class=\"all-tests\" hidden>All tests for this title</h4><p class=\"game-answer\">{}</p>",escape(game.s("answer"))));
    }
    output.push_str(&basis(game));
    let prep = game.list("before_you_start");
    if !prep.is_empty() {
        output.push_str(
            r#"<div class="game-part"><h4>Before you start</h4><ul class="before-list">"#,
        );
        for item in prep {
            let kind = item.s("kind");
            output.push_str(&format!(
                r#"<li data-kind="{kind}">{}<div><strong>{}</strong><p>{}</p>{}</div></li>"#,
                icon(preparation(kind).unwrap()),
                escape(item.s("title")),
                escape(item.s("body")),
                basis(item)
            ));
        }
        output.push_str("</ul></div>");
    }
    if entry.summarized() {
        output.push_str(
            r#"<div class="game-part"><h4>What was checked</h4><dl class="checked-list">"#,
        );
        for ((label, key), state) in [
            ("Players", "players"),
            ("Saving", "saving"),
            ("Reaching the end", "ending"),
        ]
        .into_iter()
        .zip(answers(game))
        {
            let detail = &game[key];
            let note = if detail.is_null() {
                "<p>This is a test program, not a game.</p>".into()
            } else {
                format!("<p>{}</p>{}", escape(detail.s("note")), basis(detail))
            };
            output.push_str(&format!(
                "<div><dt>{label}</dt><dd>{state}{note}</dd></div>"
            ));
        }
        output.push_str(r#"</dl></div><div class="game-part"><h4>Where it was tried</h4><ul class="where-list">"#);
        for place in &entry.places {
            let note = place.note;
            output.push_str(&format!(
                r#"<li><span class="where-name">{}</span>{}<p>{}</p><p>{}</p>{}</li>"#,
                escape(&entry.place_name(place)),
                status(label(note.s("label"))),
                escape(note.s("note")),
                supporting_check(place),
                basis(note)
            ));
        }
        let heading = if entry.revisions.len() == 1 {
            "Edition"
        } else {
            "Editions"
        };
        output.push_str(&format!(
            r#"</ul><h5>{heading}</h5><ul class="edition-list">"#
        ));
        for rev in &entry.revisions {
            let note = rev["edition_note"]
                .as_str()
                .map(|s| format!("<p>{}</p>", escape(s)))
                .unwrap_or_default();
            output.push_str(&format!(r#"<li><strong>{}</strong> <span class="game-meta">Revision {} · {}</span>{note}</li>"#,
                escape(rev.s("edition")),display(&rev["revision"]),display(&rev["region"])));
        }
        output.push_str("</ul></div>");
        output.push_str(&history(entry));
    }
    let count: usize = entry
        .revisions
        .iter()
        .map(|rev| rev.list("observations").len())
        .sum();
    let records: String = entry
        .revisions
        .iter()
        .map(|r| revision(r, entry.summarized(), modified(game.s("kind"))))
        .collect();
    output.push_str(&format!(
        "<details class=\"records\"><summary>{}<span>Recorded observations for contributors \
        <span class=\"records-count\">({count})</span></span></summary>\
        <div class=\"records-body\">{records}</div></details><p class=\"game-permalink\">\
        <a href=\"#{}\">Link to {}</a></p>",
        icon("chevron"),
        escape(&entry.anchor),
        escape(game.s("title"))
    ));
    output
}

fn identity(rev: &Value) -> String {
    let version = format!("revision {}", rev.s("revision"));
    let mut parts = vec![rev.s("region"), rev.s("edition"), &version];
    parts.extend(rev.list("catalog_names").iter().filter_map(Value::as_str));
    parts.retain(|s| !s.is_empty());
    escape(&parts.join(" "))
}

/// Keep each filtered result attached to its own edition's search terms,
/// setting and verification date.
fn matches(entry: &Entry) -> String {
    let mut output = r#"<span class="matched-results" hidden>"#.to_owned();
    for &rev in &entry.revisions {
        let attrs = format!(
            r#"data-search="{}" data-identity="{}" data-revision="game-{}""#,
            escape(&entry.search_text(Some(rev))),
            identity(rev),
            record_id(rev)
        );
        let places = entry
            .places
            .iter()
            .filter(|p| std::ptr::eq(p.revision, rev))
            .collect::<Vec<_>>();
        if places.is_empty() {
            output.push_str(&format!(
                r#"<span class="platform-result" {attrs}>{} · No platform summary.</span>"#,
                escape(rev.s("edition"))
            ));
        }
        for place in places {
            let verdict = label(place.note.s("label"));
            let name = place.note.s("name");
            let title = format!("{} on {name} · {}", verdict.name, rev.s("edition"));
            let mut details = vec![place.note.s("note")];
            if verdict.code == "playable-with-setting" {
                for step in entry.game.list("before_you_start") {
                    if step.s("kind") == "setting"
                        && place
                            .supporting
                            .iter()
                            .any(|c| step.list("sources").contains(&c["id"]))
                    {
                        details.push(step.s("body"));
                    }
                }
            }
            let status = state((&title, verdict.symbol, verdict.tone), "status");
            output.push_str(&format!(
                "<span class=\"platform-result\" {attrs} data-platform=\"{}\" data-label=\"{}\" \
                data-name=\"{}\">{status}<span class=\"game-reason\">{}</span>\
                <span class=\"checked-date\">{}</span></span>",
                escape(name),
                verdict.code,
                escape(verdict.name),
                escape(&details.join(" ")),
                supporting_check(place)
            ));
        }
    }
    output.push_str("</span>");
    output
}

fn render_entry(entry: &Entry) -> String {
    let anchor = escape(&entry.anchor);
    let code = entry.game.s("label");
    let search = escape(&entry.search_text(None));
    let row = row(entry);
    if code == "not-tried" {
        return format!(
            "<li class=\"game game-untried\" id=\"{anchor}\" data-label=\"not-tried\" \
            data-search=\"{search}\"><div class=\"game-row\">{row}</div></li>"
        );
    }
    let mut verdicts = entry
        .places
        .iter()
        .map(|p| {
            format!(
                "{} on {}",
                label(p.note.s("label")).name,
                entry.place_name(p)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    if verdicts.is_empty() {
        verdicts = label(code).name.to_owned();
    }
    let mut title = entry.game.s("title").to_owned();
    let (class, identity, matches) = if let Some(edition) = &entry.edition_label {
        title.push_str(&format!(" · {edition}"));
        (
            "game game-survey",
            format!(r#" data-identity="{}""#, identity(entry.revisions[0])),
            String::new(),
        )
    } else {
        ("game", String::new(), matches(entry))
    };
    let name = escape(&format!("{title} · {verdicts}"));
    let chevron = icon("chevron");
    let body = body(entry);
    format!(
        "<li class=\"{class}\" id=\"{anchor}\" data-label=\"{code}\" \
        data-search=\"{search}\"{identity}><details class=\"game-details\">\
        <summary class=\"game-row\" aria-label=\"{name}\">{row}{matches}{chevron}</summary>\
        <div class=\"game-body\">{body}</div></details></li>"
    )
}

pub fn render_summary(entries: &[Entry], absent: usize) -> String {
    let count = |code: &str| entries.iter().filter(|e| e.game.s("label") == code).count();
    let earned = count("playable");
    let lead = if earned == 0 {
        "No game has earned Playable yet.".into()
    } else {
        format!(
            "{} earned Playable.",
            plural(earned, "entry has", "entries have")
        )
    };
    let mut parts = Vec::new();
    let mut terms = String::new();
    for verdict in LABELS {
        let n = count(verdict.code);
        if n > 0 {
            parts.push(format!("{n} {}", verdict.phrases[usize::from(n != 1)]));
        }
        terms.push_str(&format!(
            r#"<div><dt data-tone="{}">{}{}</dt><dd>{}</dd></div>"#,
            verdict.tone,
            icon(verdict.symbol),
            escape(verdict.name),
            escape(verdict.promise)
        ));
    }
    let mut detail = if entries.is_empty() {
        "No results have been recorded.".to_owned()
    } else {
        format!(
            "Of {}, {}.",
            plural(entries.len(), "entry", "entries"),
            series(&parts)
        )
    };
    if absent > 0 {
        detail.push_str(&format!(
            " {} not been tried.",
            plural(absent, "well-known game has", "well-known games have")
        ));
    }
    let guide = link(
        &format!("{REPO}/blob/main/docs/TESTING.md#compatibility-evidence-levels"),
        "How evidence is recorded",
        "",
    );
    let mut result = format!(
        "<p class=\"verdict\"><strong>{lead}</strong> \
        <span class=\"verdict-detail\">{detail}</span></p>\
        <details class=\"label-guide\" id=\"label-guide\"><summary>{}\
        <span>What each label promises</span></summary><div class=\"guide-body\">\
        <dl class=\"label-list\">{terms}</dl>",
        icon("chevron")
    );
    result.push_str("<p><strong>Playable</strong> means default settings and full speed with sound, in a representative session on the \
        platform and edition named. If the game saves, its progress is still there after you close and reopen \
        Pinch64. It covers one player unless more are listed, and it does not promise the ending.</p>\
        <p>Every result belongs to the platform and edition it was checked on. Where results differ, the label says \
        where it holds and the other result is listed beside it.</p>\
        <p>Survey-only entries describe the automated check. Contributors review player judgments. Each answer \
        links to the observations it rests on, and older or contradictory observations stay listed under the game. ");
    result.push_str(&guide);
    result.push_str(
        "</p><p><a href=\"#catalog\">Find an exact release in the No-Intro catalog</a>, including \
        editions without a result.</p></div></details>",
    );
    format!("{}{result}", SPRITE.trim_end())
}

pub fn render_compatibility(entries: &[Entry], absent: &[Entry]) -> String {
    let mut output = vec![
        "<div class=\"list-columns\" aria-hidden=\"true\"><span></span><span>Game</span>\
        <span>Status and why</span><span>Players</span><span>Saving</span>\
        <span>Reaching the end</span><span>Verdict date</span><span></span></div>"
            .to_owned(),
    ];
    for verdict in LABELS {
        let code = verdict.code;
        let rows = if code == "not-tried" { absent } else { entries };
        let group = rows
            .iter()
            .filter(|e| e.game.s("label") == code)
            .collect::<Vec<_>>();
        if group.is_empty() {
            continue;
        }
        let count = plural(group.len(), "entry", "entries");
        let rows: String = group.into_iter().map(render_entry).collect();
        let note = if code == "not-tried" {
            let report = link(
                &format!("{REPO}/issues/new?template=bug_report.yml"),
                "Report what happened",
                "",
            );
            format!(
                "<p class=\"group-note\">These are well-known games with no recorded result. Tried one? \
                {report} with your Pinch64 build and platform.</p>"
            )
        } else {
            String::new()
        };
        let name = escape(verdict.name);
        output.push(format!("<section class=\"label-group\" id=\"label-{code}\" data-label=\"{code}\" \
            data-name=\"{name}\" aria-labelledby=\"label-{code}-heading\">\
            <div class=\"group-head\" data-tone=\"{}\"><h2 id=\"label-{code}-heading\">{}{name}</h2>\
            <span class=\"group-count\">{count}</span><p class=\"group-promise\">{}</p></div>\
            <ol class=\"game-list\">{rows}</ol>{note}</section>",verdict.tone,icon(verdict.symbol),escape(verdict.promise)));
    }
    if output.len() == 1 {
        output.push(r#"<p class="compatibility-empty">No compatibility results have been published yet.</p>"#.into());
    }
    output.join("\n")
}
