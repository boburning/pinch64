// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use serde_json::json;

pub fn game(id: &str, name: &str, hash: Option<char>) -> String {
    let attr = hash
        .map(|ch| format!(r#" sha256="{}""#, ch.to_string().repeat(64)))
        .unwrap_or_default();
    format!(
        r#"<game id="{id}" name="{name}" cloneofid="0001">
        <category>Games</category><category>Demos</category>
        <rom name="{name}.z64" size="4096" crc="12345678" md5="{}" sha1="{}"{attr} status="verified"/></game>"#,
        "b".repeat(32),
        "c".repeat(40)
    )
}

pub fn dat(games: &str) -> String {
    format!(
        "<datafile><header><id>24</id><name>{SYSTEM}</name><version>20261112-143258</version></header>{games}</datafile>"
    )
}

#[test]
fn preserve_archive_text_lowercase_hashes_missing_values_and_sort_by_name() {
    let data = dat(&(game("0007", "Z &amp; Z", Some('A')) + &game("9", "Alias", None)));
    let (_, rows) = parse_dat(data.as_bytes()).unwrap();
    assert_eq!(rows[0].id, "9");
    assert_eq!(rows[0].sha256, "");
    let row = &rows[1];
    assert_eq!(row.id, "0007");
    assert_eq!(row.filename, "Z & Z.z64");
    assert_eq!(row.categories, "Games; Demos");
    assert_eq!(row.sha256, "a".repeat(64));
}

#[test]
fn refuse_changed_scope_partial_metadata_and_conflicting_aliases() {
    let first = game("0007", "One", Some('a'));
    let alias = game("0008", "Two", None).replace("verified", "baddump");
    let valid = dat(&first);
    for data in [
        "not XML".into(),
        dat(""),
        valid.replace(">24<", ">83<"),
        valid.replace("BigEndian", "LittleEndian"),
        dat(&first.repeat(2)),
        valid.replace("4096", "0"),
        valid.replace("12345678", "?"),
        valid.replace("verified", "newstatus"),
        valid.replace(&"a".repeat(64), ""),
        valid.replace("One", ""),
        valid.replace("143258", "143"),
        valid.replace("</game>", "<rom/></game>"),
        dat(&(first.clone() + &alias)),
        dat(&(alias + &first)),
        dat(&(first.clone() + &game("8", "Alias", Some('a')).replace("4096", "8192"))),
    ] {
        assert!(parse_dat(data.as_bytes()).is_err(), "{data}");
    }
}

#[test]
fn manifest_is_bound_to_the_export_file_identity_and_exact_bytes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("site/catalog");
    fs::create_dir_all(&path).unwrap();
    let data = dat(&game("0007", "Test", None));
    fs::write(path.join(FILE), &data).unwrap();
    let manifest = json!({"version":"20261112-143258","file":FILE,"system_id":"24","name":SYSTEM,"sha256":digest(data.as_bytes())});
    for field in ["version", "file", "system_id", "name", "sha256"] {
        let mut changed = manifest.clone();
        changed[field] = json!("other");
        fs::write(path.join("manifest.json"), changed.to_string()).unwrap();
        assert!(load_catalog(root.path()).is_err());
    }
    fs::write(path.join("manifest.json"), manifest.to_string()).unwrap();
    assert_eq!(load_catalog(root.path()).unwrap().1.len(), 1);
    fs::write(path.join(FILE), format!("{data}\n")).unwrap();
    assert!(load_catalog(root.path()).is_err());
}

use crate::publication::{Evidence, Families, report, retail_groups};

#[test]
fn exact_names_and_aliases_do_not_multiply_coverage_or_lose_csv_quoting() {
    let mut games = game("0007", "Title", Some('a'));
    games += &game("8", "Alias, &quot;The&quot;", Some('a'));
    games += &game("9", "Title (Europe)", Some('d'));
    games += &game("10", "Title (Rev 1)", None);
    let (_, mut rows) = parse_dat(dat(&games).as_bytes()).unwrap();
    rows[1].filename = "Title (Fixed).z64".into();
    let revisions = [
        json!({"sha256":"a".repeat(64),"observations":[{"id":"check"}]}),
        json!({"sha256":null,"observations":[]}),
    ];
    let families = Families::from([
        ("0007".into(), "0007".into()),
        ("8".into(), "0007".into()),
        ("9".into(), "9".into()),
    ]);
    let result = report(
        &Manifest::default(),
        &rows,
        &revisions,
        |_| "record".into(),
        &families,
    )
    .unwrap();
    let totals = &result.totals;
    assert_eq!(
        (totals.retail_editions, totals.recorded_retail_editions),
        (3, 2)
    );
    assert_eq!(
        (totals.retail_titles, totals.recorded_retail_titles),
        (2, 1)
    );
    assert_eq!(
        (
            totals.linked_revisions,
            totals.linked_observations,
            totals.unlinked_revisions
        ),
        (1, 1, 1)
    );
    assert_eq!((totals.pending, totals.no_record), (1, 1));
    assert!(totals.missing_parents.contains(&"0007 -> 0001".into()));
    assert_eq!(result.aliases[&"a".repeat(64)], ["Alias, \"The\"", "Title"]);
    let index: std::collections::BTreeMap<_, _> = result
        .index
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    assert_eq!(index["title (fixed).z64"], "game-record");
    assert_eq!(index["title (europe)"], "unrecorded");
    assert_eq!(index["title (rev 1)"], "pending");
    assert!(!index.contains_key("title.z64"));
    let csv = result.csv();
    assert!(csv.starts_with('\u{feff}'));
    assert!(csv.contains("\"Alias, \"\"The\"\"\",Recorded observations,1,https://boburning.github.io/pinch64/#game-record,8,0001,Games; Demos,"));
    assert!(csv.contains("Title (Rev 1),Match pending,,,10,0001,"));
}

#[test]
fn bad_dumps_unsafe_fields_and_ambiguous_names_cannot_supply_links() {
    let (_, mut rows) =
        parse_dat(dat(&(game("1", "Demo", Some('a')) + &game("2", "Other", None))).as_bytes())
            .unwrap();
    let manifest = Manifest::default();
    let empty = Families::new();
    for name in ["DeMo", "demo.Z64", "  =SUM(2)", "@function", " +x", "-x"] {
        rows[1].filename = name.into();
        assert!(report(&manifest, &rows, &[], |_| String::new(), &empty).is_err());
    }
    rows[1].filename = "Other.z64".into();
    for row in &mut rows {
        row.status = "baddump".into();
    }
    let result = report(&manifest, &rows, &[], |_| String::new(), &empty).unwrap();
    assert_eq!(result.totals.known_bad, 2);
    assert!(
        result
            .entries
            .iter()
            .all(|v| v.evidence == Evidence::BadDump)
    );
    let revisions = [json!({"sha256":"a".repeat(64),"observations":[{"id":"proof"}]})];
    assert!(report(&manifest, &rows, &revisions, |_| "record".into(), &empty).is_err());
    assert!(
        report(
            &manifest,
            &rows,
            &[],
            |_| String::new(),
            &Families::from([("2".into(), "1".into())])
        )
        .is_err()
    );
}

#[test]
fn pinned_corpus_preserves_reviewed_edition_while_leaving_survey_rows_alone() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (mut manifest, rows) = load_catalog(&root).unwrap();
    let families = retail_groups(&root, &rows, &manifest.sha256).unwrap();
    assert!(
        !families.is_empty(),
        "Review the retail selection for the new DAT"
    );
    assert_eq!(families["0686"], families["0387"]);
    assert_eq!(families["0089"], families["0051"]);
    assert_ne!(families["0089"], families["0088"]);
    assert_eq!(families["0351"], "0349");
    for key in [
        "1168", "1070", "1084", "1128", "1066", "1074", "1210", "1161", "0788", "0162",
    ] {
        assert!(!families.contains_key(key));
    }
    let inventory = parse_json(&fs::read(root.join("docs/compatibility.json")).unwrap()).unwrap();
    let revisions = inventory["revisions"].as_array().unwrap();
    let build = |m: &Manifest| report(m, &rows, revisions, |_| "record".into(), &families).unwrap();
    let verified = build(&manifest);
    let reviewed: Vec<_> = verified
        .entries
        .iter()
        .filter(|r| !r.reviewed_sha256.is_empty())
        .collect();
    assert_eq!(reviewed.len(), 1);
    let entry = reviewed[0];
    assert_eq!(entry.row.id, "0351");
    assert!(entry.row.sha256.is_empty());
    assert!(
        verified
            .csv()
            .contains(&format!(",,{},0349\n", entry.digest()))
    );
    let obs = json!({"id":"survey-b7a2db013ff1-aee3efa-8mib"});
    assert!(
        report(
            &manifest,
            &rows,
            &[json!({"sha256":"e".repeat(64),"observations":[obs]})],
            |_| "record".into(),
            &families
        )
        .is_err()
    );
    let mut alias = entry.row.clone();
    alias.id = "9999".into();
    assert!(
        report(
            &manifest,
            &[entry.row.clone(), alias],
            revisions,
            |_| "record".into(),
            &families
        )
        .is_err()
    );
    manifest.sha256 = "0".repeat(64);
    assert!(
        retail_groups(&root, &rows, &manifest.sha256)
            .unwrap()
            .is_empty()
    );
    let prior = build(&manifest);
    assert_eq!(
        verified.totals.linked_observations - prior.totals.linked_observations,
        entry.observations
    );
}

#[test]
fn retail_requires_reviewed_roots_and_complete_unique_ids() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("site/catalog");
    fs::create_dir_all(&path).unwrap();
    let (_, mut rows) =
        parse_dat(dat(&(game("0001", "Root", None) + &game("0002", "Child", None))).as_bytes())
            .unwrap();
    let check = |rows: &[Row]| retail_groups(root.path(), rows, "new");
    assert!(check(&rows).unwrap().is_empty());
    for ids in [
        json!(["0002"]),
        json!(["0001", "0002", "0003"]),
        json!(["0001", "0001"]),
        json!(["0001", "0002"]),
    ] {
        let input = json!({"catalog_sha256":"new","excluded":{},"filtered_ids":ids});
        fs::write(path.join("retail.json"), input.to_string()).unwrap();
        assert_eq!(check(&rows).is_ok(), ids == json!(["0001", "0002"]));
    }
    rows[0].status = "baddump".into();
    assert!(check(&rows).is_err());
}
