// SPDX-License-Identifier: GPL-3.0-or-later

//! Gate A1 controls. The image is authored independently of the symbol map
//! and the decompilation key. All offsets and addresses are byte positions.

use pinch64_program::{CodeMap, MapKey, Verdict};
use serde_json::{Value, json};
use std::{fs, process::Command};

const BASE: u32 = 0x8000_1000;
const MODULE: u32 = 0x8010_0000;
const WORDS: [u32; 12] = [
    0x2402_0000,
    0x0c00_0000,
    0x2402_0002,
    0x2402_0003,
    0x2402_0004,
    0x2402_0005,
    0x2402_0006,
    0x2402_0007,
    0x2402_0008,
    0x2402_0009,
    0x2402_000a,
    0x2402_000b,
];
const HELD: [u32; 12] = [
    0x27bd_ffe8,
    0x0c04_0010,
    0x3c04_8010,
    0x2484_0123,
    0x2407_0001,
    0x2407_0002,
    0x2407_0003,
    0x2407_0004,
    0x2408_0001,
    0x8c82_0040,
    0x2408_0003,
    0x2408_0004,
];

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

fn section(rom: u32, pc: u32, names: &[&str], basis: Option<&str>) -> String {
    let basis = basis.map(|b| format!(",basis='{b}'")).unwrap_or_default();
    let functions = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            format!(
                "{{name='{name}',vram={},size=16{basis}}}",
                pc + 16 * i as u32
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "[[section]]\nname='private'\nrom={rom}\nvram={pc}\nsize={}\nfunctions=[{functions}]\n",
        names.len() * 16
    )
}

fn text() -> String {
    section(0, BASE, &["f", "g", "h"], None)
}

fn hex(words: &[u32]) -> Vec<String> {
    words.iter().map(|word| format!("{word:08x}")).collect()
}

fn entry(pc: u32, words: &[u32]) -> Value {
    json!({"vram":pc,"words":hex(words)})
}

fn key(entries: &[Value]) -> Value {
    json!({"format":"pinch64-map-key","version":1,"functions":entries})
}

fn fixed() -> Value {
    key(&[
        entry(BASE, &WORDS[..1]),
        entry(BASE + 16, &WORDS[4..6]),
        entry(BASE + 32, &WORDS[8..]),
    ])
}

fn part(offset: u32, words: &[u32]) -> Value {
    json!({"offset":offset,"words":hex(words),"fields":vec!["";words.len()]})
}

fn modules(parts: &[Value]) -> Value {
    json!({"format":"pinch64-map-key","version":2,"modules":[{"functions":parts}]})
}

fn relocatable() -> Value {
    let mut p = part(0, &[0x27bd_ffe8, 0x0c00_0000, 0x3c04_0000, 0x2484_0000]);
    p["fields"] = json!(["", "R_MIPS_26", "R_MIPS_HI16", "R_MIPS_LO16"]);
    let q = part(16, &HELD[4..8]);
    let mut r = part(32, &[HELD[8], 0x8c82_0000, HELD[10], HELD[11]]);
    r["fields"][1] = json!("R_MIPS_LO16");
    modules(&[p, q, r])
}

fn score(text: &str, words: &[u32], key: &Value, threshold: &str) -> Value {
    let map = CodeMap::parse(text.as_bytes()).unwrap();
    let key = MapKey::parse(key.to_string().as_bytes()).unwrap();
    let (verdict, data) = key.check(&map, &bytes(words), threshold, 5).unwrap();
    assert_eq!(data["verdict"], json!(verdict));
    data
}

#[test]
fn every_start_counts_but_only_place_evidence_can_qualify() {
    let s = score(&text(), &WORDS, &fixed(), "5");
    assert_eq!(s["format"], "pinch64-map-key-check");
    assert_eq!(s["version"], 2);
    assert_eq!(s["verdict"], "pass");
    assert_eq!(s["reported"], 3);
    assert_eq!(s["counted"], 3);
    assert_eq!(s["absent_share"], "0/1");
    assert_eq!(
        s["key"],
        json!({"found":3,"functions":3,"recall":"1/1","recall_percent":"100.0000"})
    );
    assert!(
        s["modules"].is_null() && s["kinds"].is_null() && s["without_call_elsewhere"].is_null()
    );
    let mut mismatched = fixed();
    mismatched["functions"][2]["words"][3] = json!("fefefefe");
    let s = score(&text(), &WORDS, &mismatched, "5");
    assert_eq!(s["key"]["recall"], "2/3");
    assert_eq!(s["absent_share"], "1/3");
    assert_eq!(s["absent_share_percent"], "33.3333");
    assert_eq!(s["lowest_absent"], json!(["0x80001020"]));
    assert_eq!(s["verdict"], "fail");
    let mut weak = fixed();
    weak["functions"][2]["words"] = json!([]);
    let s = score(&text(), &WORDS, &weak, "5");
    assert_eq!(s["verdict"], "unscored");
    assert_eq!(s["by_address_only"], 1);
    assert_eq!(s["absent"], 0);
    let mut mixed = fixed();
    mixed["functions"]
        .as_array_mut()
        .unwrap()
        .insert(0, entry(BASE, &[]));
    let s = score(&text(), &WORDS, &mixed, "5");
    assert_eq!(s["verdict"], "pass");
    assert_eq!(s["by_address_only"], 0);
    assert_eq!(s["key"]["found"], 4);
}

#[test]
fn overlays_out_of_image_and_address_only_dilution() {
    let one = section(0, BASE, &["f"], None);
    let both = one.clone() + &section(16, BASE, &["g"], None);
    let variant = key(&[entry(BASE, &WORDS[0..4]), entry(BASE, &WORDS[4..8])]);
    assert_eq!(score(&both, &WORDS, &variant, "5")["key"]["found"], 2);
    assert_eq!(
        score(&both, &WORDS, &key(&[entry(BASE, &WORDS[..1])]), "5")["absent"],
        1
    );
    for map in [
        one.replace("rom=0\n", ""),
        section(52, BASE, &["f"], None),
        section(44, BASE, &["f"], None),
    ] {
        assert_eq!(score(&map, &WORDS, &variant, "5")["absent"], 1);
    }
    let image: Vec<_> = (0..299 * 4).map(|n| 0x2405_0000 + n).collect();
    let mut text = section(0, BASE, &["f"], None);
    for i in 0..299 {
        text += &section(16 * i, MODULE, &["o"], None);
    }
    let s = score(&text, &image, &key(&[entry(MODULE, &[])]), "5");
    assert_eq!(s["absent_share"], "1/300");
    assert_eq!(s["by_address_only"], 299);
    assert_eq!(s["verdict"], "unscored");
    let s = score(&text, &image, &key(&[entry(MODULE, &image[..1])]), "5");
    assert_eq!(s["absent_share"], "299/300");
    assert_eq!(s["by_address_only"], 0);
    assert_eq!(s["verdict"], "fail");
}

#[test]
fn relocation_credit_requires_a_permitted_field_and_no_exact_alternative() {
    let f = entry(BASE, &[WORDS[0], 0x0c00_0400]);
    let reported = section(0, BASE, &["f"], None);
    let key_only = key(std::slice::from_ref(&f));
    let relocate = |kind: &str| {
        format!(
            "{reported}relocs=[{{type='{kind}',vram={},target_vram=0}}]\n",
            BASE + 4
        )
    };
    for kind in ["R_MIPS_32", "R_MIPS_HI16", "R_MIPS_LO16"] {
        assert_eq!(score(&relocate(kind), &WORDS, &key_only, "5")["absent"], 1);
    }
    let jump = relocate("R_MIPS_26");
    let s = score(&jump, &WORDS, &key_only, "5");
    assert_eq!(s["through_relocation"], 1);
    assert_eq!(s["verdict"], "pass");
    let two = key(&[entry(BASE, &WORDS[..2]), f]);
    assert_eq!(score(&jump, &WORDS, &two, "5")["through_relocation"], 0);
    let exact = key(&[entry(BASE, &WORDS[..2])]);
    assert_eq!(
        score(&relocate("R_MIPS_32"), &WORDS, &exact, "5")["absent"],
        1
    );
}

#[test]
fn basis_is_diagnostic_and_threshold_uses_the_exact_share() {
    let text = section(0, BASE, &["f"], Some("call"))
        + &section(16, BASE + 16, &["g"], Some("call_elsewhere"))
        + &section(32, BASE + 32, &["h"], None);
    let s = score(&text, &WORDS, &key(&[entry(BASE, &WORDS[..1])]), "50");
    assert_eq!(s["verdict"], "fail");
    assert_eq!(s["kinds"]["call"]["absent_share"], "0/1");
    assert_eq!(s["kinds"]["unstated"]["absent_share"], "1/1");
    assert_eq!(s["without_call_elsewhere"]["absent_share"], "1/2");
    let text = section(0, BASE, &["f"], Some("call_elsewhere"));
    assert!(
        score(&text, &WORDS, &fixed(), "0")["without_call_elsewhere"]["absent_share"].is_null()
    );
    let image: Vec<_> = (0..80).map(|n| 0x2405_0000 + n).collect();
    let text = section(0, BASE, &["f"; 20], None);
    let entries: Vec<_> = (1..20)
        .map(|i| entry(BASE + 16 * i, &image[4 * i as usize..][..1]))
        .collect();
    for (threshold, verdict) in [("4.999999", "fail"), ("5", "pass"), ("5.000001", "pass")] {
        let result = score(&text, &image, &key(&entries), threshold);
        assert_eq!(result["absent_share"], "1/20");
        assert_eq!(result["verdict"], verdict);
    }
}

#[test]
fn library_names_compare_every_report_but_keep_placeholders_unknown() {
    let mut key = fixed();
    for (i, name) in ["f", "g", "h"].iter().enumerate() {
        key["functions"][i]["library"] = json!(true);
        key["functions"][i]["name"] = json!(name);
    }
    let reported = section(0, BASE, &["f", "wrong", "func_80001020_00000020"], None);
    let result = score(&reported, &WORDS, &key, "100");
    assert_eq!(
        result["library_names"],
        json!({"library":3,"named":3,"right":1,
        "wrong":1,"unknown":1,"not_reported":0})
    );
    assert_eq!(result["verdict"], "fail");
    let mut other = key.clone();
    other["functions"][1]["library"] = json!(false);
    other["functions"][2]
        .as_object_mut()
        .unwrap()
        .remove("name");
    let result = score(&reported, &WORDS, &other, "100");
    assert_eq!(result["library_names"]["library"], 2);
    assert_eq!(result["library_names"]["named"], 1);
    assert_eq!(result["verdict"], "pass");
    let missing = score(&section(0, BASE, &["f"], None), &WORDS, &key, "5");
    assert_eq!(missing["library_names"]["not_reported"], 2);
    let both = section(0, BASE, &["f"], None) + &section(48, BASE, &["wrong"], None);
    let result = score(&both, &WORDS.repeat(2), &key, "100");
    assert_eq!(result["library_names"]["wrong"], 1);
}

#[test]
fn module_placement_needs_every_function_and_four_distinct_plain_nonzero_words() {
    let text = section(0, MODULE, &["p", "q", "r"], None);
    let result = score(&text, &HELD, &relocatable(), "0");
    assert_eq!(result["verdict"], "pass");
    assert_eq!(
        result["modules"],
        json!({"modules":1,"unplaceable":0,"placements":1,"placed":1,
        "starts":3,"fit_unsupported":0,"repeated":0,"ambiguous":0,"functions":3,"found":3,
        "recall":"1/1","recall_percent":"100.0000"})
    );
    assert!(result["key"]["recall"].is_null());
    let middle = section(16, MODULE + 16, &["q"], None);
    let result = score(&middle, &HELD, &relocatable(), "5");
    assert_eq!(result["modules"]["recall"], "1/3");
    let mut altered = HELD;
    altered[11] ^= 1;
    let result = score(&middle, &altered, &relocatable(), "5");
    assert_eq!(result["modules"]["fit_unsupported"], 1);
    assert_eq!(result["absent"], 1);
    for pc in [0, 0xffff_fff0] {
        let result = score(&section(16, pc, &["q"], None), &HELD, &relocatable(), "5");
        assert_eq!(result["modules"]["fit_unsupported"], 1);
    }
    let text = section(0, MODULE, &["p"], None);
    for words in [
        vec![1, 2, 3, 0],
        vec![1, 2, 3, 3],
        vec![0, 1, 1, 2, 2, 3, 3, 0],
        vec![1, 2, 3, 4],
    ] {
        let result = score(&text, &words, &modules(&[part(0, &words)]), "5");
        assert_eq!(
            result["modules"]["unplaceable"],
            usize::from(!words.contains(&4))
        );
    }
    let mut words = [1, 2, 3, 0x0c00_0000];
    let mut p = part(0, &words);
    p["fields"][3] = json!("R_MIPS_26");
    words[3] += 1;
    let result = score(&text, &words, &modules(&[p]), "5");
    assert_eq!(result["modules"]["unplaceable"], 1);
    assert_eq!(result["modules"]["fit_unsupported"], 1);
}

#[test]
fn module_masks_apply_only_to_relocation_bits_on_the_right_opcodes() {
    let text = section(0, MODULE, &["p"], None);
    for (kind, op, mask) in [
        ("R_MIPS_HI16", 0x3c08_0000, 0xffff),
        ("R_MIPS_LO16", 0x8c82_0000, 0xffff),
        ("R_MIPS_26", 0x0c00_0000, 0x03ff_ffff),
    ] {
        for bit in 0..32 {
            let mut words = [op, 1, 2, 3, 4];
            let mut p = part(0, &words);
            p["fields"][0] = json!(kind);
            words[0] ^= 1 << bit;
            let result = score(&text, &words, &modules(&[p]), "5");
            assert_eq!(result["absent"], usize::from(mask & (1 << bit) == 0));
        }
        let mut p = part(0, &[0x03e0_0008, 1, 2, 3, 4]);
        p["fields"][0] = json!(kind);
        let key = modules(&[p]);
        assert_eq!(
            score(&text, &[0x03e0_0008, 1, 2, 3, 4], &key, "5")["absent"],
            0
        );
        assert_eq!(
            score(&text, &[0x03e0_0009, 1, 2, 3, 4], &key, "5")["absent"],
            1
        );
    }
}

#[test]
fn repeated_module_fits_count_once_per_offset_regardless_of_input_order() {
    let main = section(0, MODULE, &["p", "q", "r"], Some("retired"));
    let again = section(0, MODULE + 0x2000, &["p", "q", "r"], Some("after_function"));
    let low = section(16, 0, &["q"], Some("call_elsewhere"));
    for text in [main.clone() + &again + &low, low.clone() + &again + &main] {
        let result = score(&text, &HELD, &relocatable(), "0");
        assert_eq!(result["reported"], 7);
        assert_eq!(result["counted"], 3);
        assert_eq!(result["modules"]["starts"], 3);
        assert_eq!(result["modules"]["placements"], 1);
        assert_eq!(result["modules"]["repeated"], 4);
        assert_eq!(result["kinds"]["retired"]["counted"], 3);
        assert!(result["kinds"]["after_function"]["absent_share"].is_null());
        assert_eq!(result["without_call_elsewhere"]["reported"], 6);
        assert_eq!(result["without_call_elsewhere"]["counted"], 3);
    }
    let second = section(48, MODULE + 0x1000, &["p", "q", "r"], None);
    let result = score(
        &(main.clone() + &second),
        &HELD.repeat(2),
        &relocatable(),
        "0",
    );
    assert_eq!(result["modules"]["placements"], 2);
    assert_eq!(result["modules"]["placed"], 1);
    assert_eq!(result["counted"], 6);
    assert_eq!(result["modules"]["found"], 3);
    let mut mixed = relocatable();
    mixed["functions"] = json!([entry(MODULE, &HELD[..1])]);
    for text in [main.clone() + &again, again + &main] {
        let result = score(&text, &HELD, &mixed, "5");
        assert_eq!(result["key"]["recall"], "1/1");
        assert_eq!(result["modules"]["starts"], 2);
        assert_eq!(result["modules"]["repeated"], 3);
        assert_eq!(result["modules"]["recall"], "2/3");
    }
}

#[test]
fn repeated_fits_do_not_dilute_absent_share_or_hide_wrong_names() {
    let main = section(0, MODULE, &["p", "q", "r"], None);
    let mut text = section(48, BASE, &["f"; 40], None);
    for i in 0..300 {
        text += &section(0, 0x8100_0000 + i * 0x100, &["p", "q", "r"], None);
    }
    text += &main;
    let mut words = HELD.to_vec();
    words.extend([0x2409_0000; 160]);
    for (limit, want) in [("93.02", "fail"), ("93.03", "pass")] {
        let result = score(&text, &words, &relocatable(), limit);
        assert_eq!(result["verdict"], want);
        assert_eq!(result["absent_share"], "40/43");
        assert_eq!(result["reported"], 943);
        assert_eq!(result["modules"]["repeated"], 900);
    }
    let mut key = relocatable();
    key["modules"][0]["functions"][1]["name"] = json!("q");
    key["modules"][0]["functions"][1]["library"] = json!(true);
    let placeholder = "func_80100010_00000410";
    for (one, other, want) in [
        ("q", "q", "right"),
        ("q", placeholder, "right"),
        (placeholder, placeholder, "unknown"),
        ("q", "wrong", "wrong"),
        ("wrong", "q", "wrong"),
    ] {
        let text =
            section(16, MODULE + 16, &[one], None) + &section(16, MODULE + 0x1000, &[other], None);
        let result = score(&text, &HELD, &key, "5");
        assert_eq!(result["library_names"][want], 1);
        assert_eq!(result["modules"]["repeated"], 1);
    }
}

#[test]
fn ambiguous_modules_do_not_claim_a_correct_name_is_a_wrong_alternative() {
    let mut key = relocatable();
    let other = key["modules"][0].clone();
    key["modules"].as_array_mut().unwrap().push(other);
    for (i, name) in ["p", "possible"].iter().enumerate() {
        key["modules"][i]["functions"][0]["name"] = json!(name);
        key["modules"][i]["functions"][0]["library"] = json!(true);
    }
    let result = score(&section(0, MODULE, &["p"], None), &HELD, &key, "5");
    assert_eq!(result["modules"]["ambiguous"], 1);
    assert_eq!(result["modules"]["found"], 2);
    assert_eq!(result["library_names"]["right"], 1);
    assert_eq!(result["library_names"]["unknown"], 1);
    assert_eq!(result["library_names"]["wrong"], 0);
    let result = score(&section(0, MODULE, &["other"], None), &HELD, &key, "5");
    assert_eq!(result["library_names"]["wrong"], 2);
}

#[test]
fn many_functions_with_a_common_prefix() {
    let mut image = Vec::new();
    let mut entries = Vec::new();
    let mut text = String::new();
    for i in 0..1000 {
        let words = [1, 2, 3, 4, 5, 6, 7, i + 10];
        entries.push(part(32 * i, &words));
        image.extend(words);
        text += &section(32 * i, MODULE + 32 * i, &["f"], None);
    }
    let result = score(&text, &image, &modules(&entries), "5");
    assert_eq!(result["modules"]["placements"], 1);
    assert_eq!(result["modules"]["found"], 1000);
    assert_eq!(result["verdict"], "pass");
}

#[test]
fn strict_keys_maps_and_thresholds() {
    let refused = |v: Value| assert!(MapKey::parse(v.to_string().as_bytes()).is_err(), "{v}");
    for bad in [
        json!({}),
        json!(null),
        key(&[]),
        modules(&[]),
        key(&[entry(BASE, &[]), entry(BASE, &[])]),
        key(&[entry(8, &[]), entry(4, &[])]),
        key(&[entry(BASE, &[2]), entry(BASE, &[1])]),
        key(&[entry(u32::MAX - 3, &[1, 2])]),
        modules(&[part(4, &[1]), part(4, &[2])]),
        modules(&[part(8, &[1]), part(4, &[2])]),
        modules(&[part(u32::MAX - 3, &[1, 2])]),
        modules(&[part(0, &[])]),
    ] {
        refused(bad);
    }
    for mut bad in [fixed(), relocatable()] {
        let is_module = bad.get("modules").is_some();
        let value = bad.clone();
        for version in [json!(false), json!(1.0), json!(3)] {
            bad["version"] = version;
            refused(bad.clone());
        }
        let mut extra = value.clone();
        extra["unexpected"] = json!(0);
        refused(extra);
        let path = if is_module {
            "/modules/0/functions/0"
        } else {
            "/functions/0"
        };
        let address = if is_module { "offset" } else { "vram" };
        for (field, bad_value) in [
            ("name", json!("")),
            ("name", json!(null)),
            ("library", json!(1)),
            ("extra", json!(0)),
            ("words", json!(["0C000000"])),
            ("words", json!(["00000000\n"])),
            ("words", json!([0])),
            ("words", json!(vec!["00000000"; 9])),
            (address, json!(-1)),
            (address, json!(1)),
            (address, json!(1u64 << 32)),
            (address, json!(true)),
            (address, json!(4.0)),
        ] {
            let mut changed = value.clone();
            changed.pointer_mut(path).unwrap()[field] = bad_value;
            refused(changed);
        }
    }
    for field in [
        json!("R_MIPS_32"),
        json!("r_mips_26"),
        json!("R_MIPS_16"),
        json!(null),
        json!([]),
    ] {
        let mut bad = relocatable();
        bad["modules"][0]["functions"][0]["fields"][1] = field;
        refused(bad);
    }
    let key = MapKey::parse(fixed().to_string().as_bytes()).unwrap();
    for bad in [
        "section=[]".to_string(),
        text() + &text(),
        section(0, BASE, &["a"], Some("unknown")),
    ] {
        assert!(
            key.check(
                &CodeMap::parse(bad.as_bytes()).unwrap(),
                &bytes(&WORDS),
                "5",
                0
            )
            .is_err()
        );
    }
    for limit in ["05", "-3", "5e0", "100.000001"] {
        assert!(
            key.check(
                &CodeMap::parse(text().as_bytes()).unwrap(),
                &bytes(&WORDS),
                limit,
                0
            )
            .is_err()
        );
    }
}

#[test]
fn cli_preserves_diagnostic_counts_and_distinct_statuses_without_exposing_names() {
    let tmp = tempfile::tempdir().unwrap();
    let path = |name: &str| tmp.path().join(name);
    fs::write(path("private-map"), text()).unwrap();
    fs::write(path("private-image"), bytes(&WORDS)).unwrap();
    for (data, status) in [
        (fixed(), Verdict::Pass),
        (key(&[entry(BASE, &WORDS[..1])]), Verdict::Fail),
        (key(&[entry(BASE, &[])]), Verdict::Unscored),
    ] {
        fs::write(path("private-key"), data.to_string()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_pinch64-program"))
            .current_dir(tmp.path())
            .args(["map-key", "private-map", "private-image", "private-key"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(status.status().into()));
        assert!(output.stderr.is_empty());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains("private"));
        let report: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(report["verdict"], json!(status));
        assert!(report.get("lowest_absent").is_none());
    }
    for args in [
        vec!["private-map", "private-image", "private-absent"],
        vec![
            "--list",
            "01",
            "private-map",
            "private-image",
            "private-key",
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_pinch64-program"))
            .current_dir(tmp.path())
            .arg("map-key")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(
            !String::from_utf8(output.stderr)
                .unwrap()
                .contains("private")
        );
    }
}
