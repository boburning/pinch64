// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_catalog::{Manifest, Row as DatRow};
use serde_json::json;

const DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SHA1: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn fragment() -> Value {
    let record = json!({"id":"survey-test","origin":"project","tested_at":"2026-12-15","build":"a".repeat(40),
        "host":"test","adapter":"headless rdp","cpu":"reference","rdram_mib":4,"setup":"one route","scenario":"boot",
        "level":"Boots","outcome":"passed","result":"observed","limits":"no gameplay","evidence":[]});
    let revision = json!({"title":"Public header","revision":"1","region":"NTSC-U","image":"Private image",
        "sha256":DIGEST,"save_board":null,"observations":[record]});
    json!({"version":1,"revisions":[revision],"survey_sha1":{DIGEST:SHA1},
        "catalog_matches":[{"archive_id":"omit me"}]})
}

fn evidence() -> Vec<String> {
    vec!["https://example.org/report".into()]
}

fn catalog() -> Catalog {
    Catalog {
        manifest: Manifest::default(),
        rows: vec![],
    }
}

#[test]
fn insertion_preserves_the_shipped_inventory_and_the_order_of_opaque_fields() {
    let bytes = include_bytes!("../../../../../docs/compatibility.json");
    let inventory = parse_json(bytes).unwrap();
    let fragment = fragment();
    let plan = Additions::plan(&inventory, &fragment, &HashSet::new(), &evidence()).unwrap();
    assert_eq!(plan.added, 1);
    let updated = String::from_utf8(apply(bytes, plan).unwrap()).unwrap();
    let original = std::str::from_utf8(bytes).unwrap();
    // No churn in any existing field. Insertion starts after the final
    // revision's closing brace.
    assert!(updated.starts_with(original.trim_end_matches("\n  ]\n}\n")));
    let mut after = parse_json(updated.as_bytes()).unwrap();
    let row = after["revisions"].as_array_mut().unwrap().pop().unwrap();
    assert_eq!(after, inventory);
    assert_eq!(row["observations"][0]["evidence"], json!(evidence()));
    assert!(!updated.contains("survey_sha1") && !updated.contains("omit me"));
}

#[test]
fn curate_by_digest_only_and_keep_all_changes_atomic_even_on_conflicting_ids() {
    let root = tempfile::tempdir().unwrap();
    let inventory = root.path().join("inventory.json");
    let records = root.path().join("records.json");
    let curated = format!(
        r#"{{"version":1,"games":[{{"opaque":"untouched"}}],"revisions":[
        {{"title":"Unmatched","sha256":null,"observations":[]}},
        {{"title":"Curated","sha256":"{DIGEST}","observations":[{{"id":"older","arbitrary":5}}],"edition":"keep"}}
    ]}}"#
    );
    fs::write(&inventory, curated).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&inventory, fs::Permissions::from_mode(0o644)).unwrap();
    }
    let fragment = fragment();
    fs::write(&records, encoded(&fragment).unwrap()).unwrap();
    let run = || merge(&catalog(), &inventory, &records, &evidence());
    assert_eq!(run().unwrap(), ExitCode::SUCCESS);
    let before = fs::read(&inventory).unwrap();
    let doc = parse_json(&before).unwrap();
    assert_eq!(doc["revisions"].as_array().unwrap().len(), 2);
    let added = &doc["revisions"][1];
    assert_eq!(added["title"], "Curated");
    assert_eq!(added["edition"], "keep");
    assert_eq!(added["observations"].as_array().unwrap().len(), 2);
    assert_eq!(added["observations"][0]["arbitrary"], 5);
    assert_eq!(run().unwrap(), ExitCode::SUCCESS);
    assert_eq!(fs::read(&inventory).unwrap(), before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&inventory).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }
    let mut changed = fragment.clone();
    let mut fresh = fragment["revisions"][0].clone();
    fresh["observations"][0]["id"] = json!("fresh");
    changed["revisions"][0]["observations"][0]["host"] = json!("different");
    changed["revisions"]
        .as_array_mut()
        .unwrap()
        .insert(0, fresh);
    fs::write(&records, encoded(&changed).unwrap()).unwrap();
    assert!(
        run()
            .unwrap_err()
            .to_string()
            .contains("conflicting observation")
    );
    assert_eq!(fs::read(&inventory).unwrap(), before);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
}

#[test]
fn skip_unsettled_results_and_recheck_bad_dumps_even_without_a_dat_sha256() {
    let inventory = json!({"version":1,"revisions":[]});
    let mut catalog = catalog();
    catalog.rows.push(DatRow {
        status: "baddump".into(),
        sha1: SHA1.into(),
        ..Default::default()
    });
    let bad = catalog.bad_digests();
    let check = |fragment: &Value| Additions::plan(&inventory, fragment, &bad, &evidence());
    let mut data = fragment();
    assert!(
        check(&data)
            .err()
            .unwrap()
            .to_string()
            .contains("known bad dump")
    );
    for invalid in [Value::Null, json!({}), json!({DIGEST:"invalid"})] {
        data["survey_sha1"] = invalid;
        assert!(
            check(&data)
                .err()
                .unwrap()
                .to_string()
                .contains("SHA-1 data")
        );
    }
    data.as_object_mut().unwrap().remove("survey_sha1");
    // A legacy fragment without SHA-1 can be checked only by SHA-256.
    assert_eq!(check(&data).unwrap().added, 1);
    assert!(Additions::plan(&inventory, &data, &HashSet::from([DIGEST]), &evidence()).is_err());
    for outcome in ["timed out", "harness error"] {
        data["revisions"][0]["observations"][0]["outcome"] = json!(outcome);
        let changes = check(&data).unwrap();
        assert_eq!((changes.added, changes.unsettled), (0, 1));
    }
    data["revisions"][0]["private"] = json!("unexpected");
    assert!(check(&data).is_err());
}
