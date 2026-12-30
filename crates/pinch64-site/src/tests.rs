// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use evidence::validate_inventory;
use games::{render_compatibility, render_summary};
use view::{player_entries, untried_entries};

mod releases;

fn check(id: &str, outcome: &str) -> Value {
    json!({"id":id,"outcome":outcome,"origin":"project","build":"b".repeat(40),
        "host":"Linux with software renderer","adapter":"headless","cpu":null,
        "rdram_mib":4,"setup":"Erased save","scenario":"Reach the title","level":"Title/menu",
        "result":"Authored fixture","limits":"Example only",
        "evidence":[format!("{REPO}/issues/39#issuecomment-123")]})
}

fn revision(region: &str, observation: Value) -> Value {
    json!({"title":"Fixture","revision":"1","region":region,"sha256":null,"save_board":"EEPROM",
        "image":"Private source identity withheld","observations":[observation]})
}

fn summarized(label: &str) -> Value {
    let mut first = revision("NTSC", check("before", "failed"));
    let mut second = revision("PAL", check("after", "passed"));
    for rev in [&mut first, &mut second] {
        rev["game"] = json!("fixture");
        rev["edition"] = json!(format!("{}, v1.0", rev.s("region")));
    }
    let answer = |state: &str| json!({"state":state,"note":"Recorded note","sources":["after"]});
    let mut game = json!({
        "id":"fixture","title":"Fixture","kind":"homebrew","summary":"Reason","answer":"Answer",
        "sources":["after"],"players":{"checked":1,"max":4,"note":"One player","sources":["after"]},
        "saving":answer("works"),"ending":answer("not-checked"),
        "platforms":[{"name":"Linux","note":"Tested","sources":["after"]}],
    });
    if label == "known-problem" {
        game["platforms"][0]["sources"] = json!(["before"]);
        game["platforms"][0]["problem"] = json!(true);
    }
    if matches!(
        label,
        "playable" | "playable-with-setting" | "played-to-end"
    ) {
        let item = &mut second["observations"][0];
        item["adapter"] = json!("Slint");
        item["level"] = json!("Playable");
        item["platform"] = json!("Linux");
        item["default_settings"] = json!(label == "playable");
        if label == "playable-with-setting" {
            game["before_you_start"] = json!([{"kind":"setting","body":"Select 8 MiB.","title":"Set memory","sources":["after"]}]);
        }
        if label == "played-to-end" {
            item["level"] = json!("Verified through completion");
            game["ending"] = answer("reached");
        }
    }
    json!({"version":1,"revisions":[first,second],"games":[game]})
}

fn render(mut data: Value) -> String {
    validate_inventory(&mut data).unwrap();
    render_compatibility(&player_entries(&data).unwrap(), &[])
}

fn at<'a>(value: &'a mut Value, path: &str) -> &'a mut Value {
    value.pointer_mut(path).unwrap()
}

#[test]
fn strict_required_fields_identifiers_levels_and_evidence_links() {
    let valid = summarized("early-test");
    for (field, bad) in [
        ("id", json!("before")),
        ("id", json!("bad\"id")),
        ("build", json!("main")),
        ("level", json!("Playble")),
        ("rdram_mib", json!(true)),
        ("rdram_mib", json!(0)),
        ("tested_at", json!("2025-02-29")),
        ("tested_at", json!("2026-01-02T00:00:00")),
        ("compared_with", json!("after")),
        ("compared_with", json!("unknown")),
        ("evidence", json!(["http://example.org"])),
        ("evidence", json!(["https://x:y@example.org"])),
        ("evidence", json!(["https://example.org\\oops"])),
        (
            "evidence",
            json!(["https:/example.org/report?next=https://example.org"]),
        ),
        ("evidence", json!(["https://bad host"])),
    ] {
        let mut data = valid.clone();
        data["revisions"][1]["observations"][0][field] = bad;
        assert!(validate_inventory(&mut data).is_err(), "{field}");
    }
    for field in [
        "cpu",
        "build",
        "limits",
        "setup",
        "origin",
        "scenario",
        "level",
        "result",
        "rdram_mib",
    ] {
        let mut data = valid.clone();
        data["revisions"][0]["observations"][0]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(validate_inventory(&mut data).is_err(), "{field}");
    }
    let mut bad = valid;
    bad["revisions"][0]["sha256"] = json!("a".repeat(64));
    bad["revisions"][1]["sha256"] = json!("a".repeat(64));
    assert!(validate_inventory(&mut bad).is_err());
}

#[test]
fn derive_each_label_and_promote_each_summary_without_losing_record_links() {
    for verdict in &labels::LABELS[..5] {
        let mut data = summarized(verdict.code);
        let alias = record_id(&data["revisions"][0]);
        validate_inventory(&mut data).unwrap();
        let entries = player_entries(&data).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].game["label"], verdict.code);
        let source = render_compatibility(&entries, &[]);
        let guide = render_summary(&entries, 0);
        assert_eq!(
            guide.contains("1 entry has earned Playable"),
            verdict.code == "playable"
        );
        for text in [
            verdict.name,
            verdict.promise,
            "#icon-",
            "id=\"observation-before\"",
            "id=\"observation-after\"",
            "id=\"game-fixture\"",
            &format!("id=\"game-{alias}\""),
        ] {
            assert!(source.contains(text), "{text}");
        }
        assert!(
            validate_inventory(&mut data).is_err(),
            "authored labels must be refused"
        );
    }
}

#[test]
fn every_player_claim_needs_its_own_pass_and_citations() {
    for (path, bad) in [
        ("sources", json!(["before"])),
        ("players/sources", json!(["before"])),
        ("players/checked", json!(0)),
        ("players/max", json!(0)),
        ("saving/sources", json!(["before"])),
        ("saving/state", json!("not-applicable")),
        ("ending/state", json!("reached")),
        ("platforms/0/name", json!("Other")),
        ("platforms/0/sources", json!(["before", "after"])),
        ("platforms/0/problem", json!(false)),
    ] {
        let mut data = summarized("playable");
        if path.ends_with("problem") {
            data["games"][0]["platforms"][0]["problem"] = bad;
        } else {
            *at(&mut data, &format!("/games/0/{path}")) = bad;
        }
        assert!(validate_inventory(&mut data).is_err(), "{path}");
    }
    let mut data = summarized("playable-with-setting");
    data["games"][0]["before_you_start"] = json!([]);
    assert!(validate_inventory(&mut data).is_err());
    let mut data = summarized("playable");
    data["games"][0]["saving"]["state"] = json!("not-applicable");
    for rev in data["revisions"].as_array_mut().unwrap() {
        rev["save_board"] = Value::Null;
    }
    validate_inventory(&mut data).unwrap();
    assert_eq!(data["games"][0]["label"], "playable");
}

#[test]
fn only_interactive_matching_platforms_can_qualify() {
    for (field, value) in [
        ("adapter", json!("headless run")),
        ("adapter", Value::Null),
        ("host", Value::Null),
        ("build", Value::Null),
        ("evidence", json!([])),
    ] {
        let mut data = summarized("playable");
        data["revisions"][1]["observations"][0][field] = value;
        validate_inventory(&mut data).unwrap();
        assert_eq!(data["games"][0]["label"], "early-test");
    }
    for field in ["default_settings", "platform"] {
        let mut data = summarized("playable");
        data["revisions"][1]["observations"][0]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(validate_inventory(&mut data).is_err());
    }
    let mut legacy = summarized("early-test");
    let other = json!({"name":"Windows","note":"other setup","sources":["after"]});
    legacy["games"][0]["platforms"]
        .as_array_mut()
        .unwrap()
        .push(other);
    assert!(validate_inventory(&mut legacy).is_err());
    let mut duplicate = summarized("playable");
    let first = duplicate["games"][0]["platforms"][0].clone();
    duplicate["games"][0]["platforms"]
        .as_array_mut()
        .unwrap()
        .push(first);
    assert!(validate_inventory(&mut duplicate).is_err());
}

fn retry(outcome: &str) -> Value {
    let mut data = summarized("playable");
    let rows = data["revisions"][1]["observations"].as_array_mut().unwrap();
    rows[0]["tested_at"] = json!("2026-12-11T08:00:00Z");
    let mut attempt = check("retry", outcome);
    attempt["platform"] = json!("Linux");
    attempt["tested_at"] = json!("2026-12-11T10:00:00Z");
    rows.push(attempt);
    data
}

#[test]
fn unresolved_failures_and_timeouts_include_uncited_rechecks_and_direct_comparisons() {
    for outcome in ["failed", "timed out", "timeout"] {
        let mut data = retry(outcome);
        assert!(
            format!("{:#}", validate_inventory(&mut data).unwrap_err())
                .contains("retry conflicts with after")
        );
        data["revisions"][1]["observations"][1]["scenario"] = json!("Another scenario");
        data["revisions"][1]["observations"][1]["compared_with"] = json!("after");
        assert!(validate_inventory(&mut data).is_err());
        data["games"][0]["platforms"][0]["sources"] = json!(["after", "retry"]);
        data["games"][0]["before_you_start"] = json!([{"kind":"caution","title":"Note","body":"Different objectives.","sources":["after","retry"]}]);
        validate_inventory(&mut data).unwrap();
    }
}

#[test]
fn a_later_pass_must_recheck_the_same_claim() {
    let mut data = retry("failed");
    let mut newer = data["revisions"][1]["observations"][0].clone();
    newer["id"] = json!("later");
    newer["tested_at"] = json!("2026-12-11T12:00:00Z");
    data["revisions"][1]["observations"]
        .as_array_mut()
        .unwrap()
        .push(newer);
    for field in [
        "sources",
        "players/sources",
        "saving/sources",
        "platforms/0/sources",
    ] {
        *at(&mut data, &format!("/games/0/{field}")) = json!(["after", "later"]);
    }
    for field in ["scenario", "setup", "adapter", "cpu", "host"] {
        let mut changed = data.clone();
        changed["revisions"][1]["observations"][2][field] = json!("different");
        assert!(validate_inventory(&mut changed).is_err(), "{field}");
    }
    let mut workaround = data.clone();
    workaround["revisions"][1]["observations"][2]["default_settings"] = json!(false);
    workaround["games"][0]["before_you_start"] =
        json!([{"kind":"setting","title":"Setting","body":"Change","sources":["later"]}]);
    assert!(validate_inventory(&mut workaround).is_err());
    validate_inventory(&mut data).unwrap();
}

#[test]
fn problems_need_actual_failures_and_do_not_borrow_newer_verdict_dates() {
    let mut data = retry("failed");
    data["games"][0]["platforms"][0]["problem"] = json!(true);
    assert!(validate_inventory(&mut data).is_err());
    data["games"][0]["platforms"][0]["sources"] = json!(["after", "retry"]);
    for date in [
        json!("2026-12-10"),
        json!("2026-12-11T08:01:00+01:00"),
        Value::Null,
    ] {
        let mut stale = data.clone();
        stale["revisions"][1]["observations"][1]["tested_at"] = date;
        assert!(validate_inventory(&mut stale).is_err());
    }
    let mut later = check("later", "passed");
    later["tested_at"] = json!("2026-12-15");
    data["revisions"][1]["observations"]
        .as_array_mut()
        .unwrap()
        .push(later);
    data["games"][0]["platforms"][0]["sources"] = json!(["after", "retry", "later"]);
    let html = render(data);
    assert!(html.contains(r#"Problem <time datetime="2026-12-11">"#));
    assert!(html.contains(r#"Last check <time datetime="2026-12-15">"#));
}

#[test]
fn completion_requires_verified_play_and_default_play_takes_the_headline() {
    let mut data = summarized("played-to-end");
    let mut playable = summarized("playable")["revisions"][1]["observations"][0].clone();
    playable["id"] = json!("playable");
    data["revisions"][1]["observations"]
        .as_array_mut()
        .unwrap()
        .push(playable);
    for field in [
        "sources",
        "players/sources",
        "saving/sources",
        "platforms/0/sources",
    ] {
        *at(&mut data, &format!("/games/0/{field}")) = json!(["after", "playable"]);
    }
    let mut bad = data.clone();
    bad["games"][0]["ending"]["sources"] = json!(["playable"]);
    assert!(validate_inventory(&mut bad).is_err());
    validate_inventory(&mut data).unwrap();
    assert_eq!(data["games"][0]["label"], "playable");
}

#[test]
fn survey_evidence_is_not_interactive_and_leaves_mixed_results_visible() {
    let mut pass = check("survey-1", "passed");
    pass["level"] = json!("Boots");
    let mut rev = revision("PAL", pass);
    rev["observations"]
        .as_array_mut()
        .unwrap()
        .push(check("survey-2", "failed"));
    let mut data = json!({"version":1,"revisions":[rev]});
    assert!(render(data.clone()).contains("Mixed automated results."));
    data["revisions"][0]["observations"][0]["level"] = json!("Playable");
    data["revisions"][0]["observations"][0]["platform"] = json!("Linux");
    assert!(validate_inventory(&mut data).is_err());
    let mut data = summarized("early-test");
    data["revisions"][0]["observations"][0]["id"] = json!("survey-1");
    data["games"][0]["players"]["sources"] = json!(["survey-1"]);
    assert!(validate_inventory(&mut data).is_err());
    data["games"][0]["players"]["sources"] = json!(["after"]);
    data["games"][0]["platforms"][0]["sources"] = json!(["survey-1"]);
    assert!(validate_inventory(&mut data).is_err());
}

fn project(kind: &str) -> Value {
    let mut data = summarized("playable");
    data["games"][0]["kind"] = json!(kind);
    data["games"][0]["platforms"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"Linux","note":"Blocked","problem":true,"sources":["before"]}));
    for (index, hash) in ["a", "b"].into_iter().enumerate() {
        let rev = &mut data["revisions"][index];
        rev["sha256"] = json!(hash.repeat(64));
        rev["image"] = json!("https://example.org/release");
        rev["edition_note"] = json!("Cleared release");
    }
    data
}

#[test]
fn modified_outputs_need_distinct_names_manual_evidence_and_provenance() {
    for kind in ["hack", "randomizer", "translation"] {
        let data = project(kind);
        let html = render(data.clone());
        assert!(html.contains("Output SHA-256"));
        assert!(html.contains("Playable on Linux · PAL, v1.0"));
        assert!(html.contains("Known problem on Linux · NTSC, v1.0"));
        for (key, bad) in [
            ("edition", json!("pál v1.0")),
            ("sha256", Value::Null),
            ("image", json!("file:///local")),
            ("edition_note", json!("")),
            ("revision", Value::Null),
            ("observations", json!([])),
        ] {
            let mut bad_project = data.clone();
            bad_project["revisions"][0][key] = bad;
            assert!(validate_inventory(&mut bad_project).is_err(), "{key}");
        }
    }
    let mut failed = project("hack");
    failed["games"][0]["players"]["checked"] = json!(0);
    assert!(validate_inventory(&mut failed).is_err());
    failed["revisions"][1]["observations"][0]["level"] = json!("Boots");
    assert!(render(failed).contains("Players not checked"));
}

#[test]
fn search_history_and_attributes_preserve_each_edition_and_literal_text() {
    let mut data = retry("failed");
    data["revisions"][1]["observations"][1]["compared_with"] = json!("after");
    data["revisions"][1]["observations"][1]["tested_at"] = json!("2026-12-09");
    data["revisions"][0]["title"] = json!("<img src=x> & \"@@LABEL@@\"");
    data["revisions"][0]["observations"][0]["result"] = json!("<script>oops()</script>");
    let html = render(data);
    assert!(!html.contains("<img") && !html.contains("<script>"));
    assert!(html.contains("&lt;img src=x&gt; &amp; &quot;@@LABEL@@&quot;"));
    assert!(
        html.contains(r##"Compared with <a href="#observation-after">after</a>, which worked"##)
    );
    let history = html.split_once(r#"class="history-list""#).unwrap().1;
    assert!(history.find("11 Dec 2026").unwrap() < history.find("9 Dec 2026").unwrap());
    assert!(history.contains("1 check has no recorded date."));
    assert_eq!(
        source::fold("Straße! Crème ＡＢＣ JUIC’N"),
        "strasse creme abc juicn"
    );
    let settings = render(summarized("playable-with-setting"));
    assert!(settings.contains("Tested Select 8 MiB."));
    assert!(settings.contains("NTSC, v1.0 · No platform summary."));
    assert!(!settings.contains("history-list"));
}

#[test]
fn untried_titles_must_not_overlap_search_aliases_or_lose_unknown_status() {
    let mut rev = revision("PAL", check("before", "failed"));
    rev["title"] = json!("MARIOKART64");
    rev["catalog_names"] = json!(["Edition One"]);
    let data = json!({"version":1,"revisions":[rev]});
    let entries = player_entries(&data).unwrap();
    for titles in [
        json!([{"title":"Mário Kart 64"}]),
        json!([{"title":"MK 64"}]),
        json!([{"title":"Edition One"}]),
        json!([{"title":"A"},{"title":"a"}]),
        json!([{"title":"New","players":false}]),
    ] {
        assert!(untried_entries(&json!({"version":1,"titles":titles}), &entries).is_err());
    }
    let absent = untried_entries(
        &json!({"version":1,"titles":[{"title":"Untested","players":4}]}),
        &entries,
    )
    .unwrap();
    let html = render_compatibility(&entries, &absent);
    assert!(html.contains("Unknown, not broken.") && html.contains("0 of 4 players checked"));
}

#[test]
fn twin_dumps_and_promoted_editions_never_share_an_anchor() {
    let mut a = revision("PAL", check("survey-1", "failed"));
    let mut b = revision("PAL", check("survey-2", "failed"));
    assert!(player_entries(&json!({"revisions":[a,b]})).is_err());
    a["sha256"] = json!("a".repeat(64));
    b["sha256"] = json!("b".repeat(64));
    let html = render(json!({"version":1,"revisions":[a,b]}));
    assert!(html.contains("image aaaaaaaa") && html.contains("image bbbbbbbb"));
}

#[test]
fn template_substitution_is_complete_and_single_pass() {
    let fields = [("@@A@@", "@@B@@"), ("@@B@@", "text")];
    assert_eq!(template("@@A@@ @@B@@", &fields).unwrap(), "@@B@@ text");
    assert!(template("@@A@@", &fields).is_err());
    assert!(template("@@A@@ @@B@@ @@EXTRA@@", &fields).is_err());
}
