// SPDX-License-Identifier: GPL-3.0-or-later

//! An authored image with four words per function. All expectations below
//! are counts from the listing, independent of the builder and emulator.

use pinch64_program::{CodeMap, RetireRecord, Verdict, digest, measure};
use serde_json::{Value, json};

const F: u32 = 0x8000_1000;
const G: u32 = F + 16;
const H: u32 = G + 16;
const FAR: u32 = 0x8000_2000;
const WORD: u32 = 0x2402_0000;
const OTHER: u32 = 0x3c1c_8001;

const MAP: &str = r#"
[[section]]
name = "private_main"
rom = 0
vram = 0x80001000
size = 48
functions = [
    { name = "private_f", vram = 0x80001000, size = 16 },
    { name = "private_g", vram = 0x80001010, size = 16 },
    { name = "private_h", vram = 0x80001020, size = 16 },
]
"#;

fn image() -> Vec<u8> {
    (WORD..WORD + 12).flat_map(u32::to_be_bytes).collect()
}

fn record(image: &[u8], rows: &[(u32, u32, u64)], calls: &[(u32, u32)]) -> Value {
    let mut instructions = rows.to_vec();
    instructions.sort_unstable();
    let mut targets = calls.to_vec();
    targets.sort_unstable();
    json!({"format":"pinch64-retire-record","version":1,
        "cartridge_sha256":digest(image),"from_request":3,"requests":5,
        "retired":rows.iter().map(|row|row.2).sum::<u64>(),"idle_skipped":0,
        "instructions":instructions,"call_targets":targets})
}

fn mixed() -> Value {
    let mut rows: Vec<_> = (0..8)
        .map(|i| (F + 4 * i, WORD + i, if i < 4 { 10 } else { 5 }))
        .collect();
    rows.extend([(FAR, OTHER, 7), (H, OTHER, 3)]);
    record(&image(), &rows, &[(F, WORD), (G, WORD + 4)])
}

fn score(data: &Value, map: &str, image: &[u8], threshold: &str) -> Value {
    let record = RetireRecord::parse(data.to_string().as_bytes()).unwrap();
    let symbols = CodeMap::parse(map.as_bytes()).unwrap();
    measure(&record, &symbols, image, threshold, 0, false)
        .unwrap()
        .1
}

#[test]
fn ratios_and_decisions_use_unrounded_counts() {
    let mut data = mixed();
    data["idle_skipped"] = json!(41);
    // f ten times and g five times give 60/70. With 41 unplaced idle
    // retirements the estimate is 60/111. Neither changes the scored share.
    let image = image();
    let result = score(&data, MAP, &image, "95");
    assert_eq!(
        result,
        json!({
            "format":"pinch64-map-share","version":3,"verdict":"fail",
            "threshold_percent":"95","retired":70,"inside":60,"inside_masked":0,
            "share":"6/7","share_percent":"85.7142","share_exact":"6/7","share_exact_percent":"85.7142",
            "masked_changes_verdict":false,"share_with_idle":"20/37","share_with_idle_percent":"54.0540",
            "idle_changes_verdict":false,
            "outside":{"uncovered":7,"other_bytes":3,"relocation_unverified":0,"excluded":0},
            "idle_skipped":41,"idle_inside":0,"idle_placed":false,"from_request":3,"requests":5,
            "functions":{"mapped":3,"reached":2,"excluded":0,"smallest_bytes":16,"median_bytes":16},
            "call_targets":2,"image":"cartridge"
        })
    );
    for (threshold, verdict) in [
        ("85.7142", "pass"),
        ("85.714285", "pass"),
        ("85.714286", "fail"),
        ("85.7143", "fail"),
        ("0", "pass"),
        ("100", "fail"),
    ] {
        let report = score(&data, MAP, &image, threshold);
        assert_eq!(report["verdict"], verdict);
        assert_eq!(report["threshold_percent"], threshold);
    }
    let record = RetireRecord::parse(data.to_string().as_bytes()).unwrap();
    let symbols = CodeMap::parse(MAP.as_bytes()).unwrap();
    for bad in [
        "",
        "95%",
        "+95",
        "-1",
        "1e2",
        "095",
        "95.",
        ".5",
        "95.1234567",
        "101",
        "100.000001",
        "999",
    ] {
        assert!(
            measure(&record, &symbols, &image, bad, 0, false).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn idle_places_require_only_inside_words_at_that_pc() {
    let image = image();
    for (pc, idle_inside, estimated) in
        [(F, 80, "99/100"), (F + 4, 0, "19/100"), (FAR, 0, "19/100")]
    {
        let mut data = record(&image, &[(F, WORD, 19), (FAR, OTHER, 1)], &[]);
        data["idle_skipped"] = json!(80);
        data["idle"] = json!([[pc, 80]]);
        assert_eq!(score(&data, MAP, &image, "95")["idle_inside"], 0);
        data["version"] = json!(2);
        let report = score(&data, MAP, &image, "95");
        assert_eq!(report["verdict"], "pass");
        assert_eq!(report["idle_placed"], true);
        assert_eq!(report["idle_inside"], idle_inside);
        assert_eq!(report["share_with_idle"], estimated);
        assert_eq!(report["idle_changes_verdict"], pc != F);
    }
    let mut data = record(&image, &[(F, WORD, 19), (F, OTHER, 1)], &[]);
    data["version"] = json!(2);
    data["idle"] = json!([[F, 80]]);
    data["idle_skipped"] = json!(80);
    assert_eq!(score(&data, MAP, &image, "95")["idle_inside"], 0);
    // Each file counter fits in u64. The displayed sum of counted and
    // skipped retirements need not.
    let mut full = record(&image, &[(F, WORD, u64::MAX)], &[]);
    full["idle_skipped"] = json!(u64::MAX);
    let result = score(&full, MAP, &image, "100");
    assert_eq!(result["share"], "1/1");
    assert_eq!(result["share_with_idle"], "1/2");
    assert_eq!(result["idle_changes_verdict"], true);
}

fn relocation(kind: &str, pc: u32) -> String {
    format!("\n[[section.relocs]]\ntype = '{kind}'\nvram = {pc}\ntarget_vram = 0\n")
}

#[test]
fn each_relocation_masks_only_its_own_opcode_and_field() {
    let low: &[u32] = &[
        9, 13, 26, 27, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 49, 53, 55, 57,
        61, 63,
    ];
    for (kind, ops, mask) in [
        ("R_MIPS_HI16", &[15][..], 0xffff),
        ("R_MIPS_LO16", low, 0xffff),
        ("R_MIPS_26", &[2, 3][..], 0x03ff_ffff),
        ("R_MIPS_32", &[][..], 0),
    ] {
        let map = MAP.to_owned() + &relocation(kind, F);
        for opcode in 0..64u32 {
            let stored = opcode << 26 | 0x0085_0000;
            let bytes = stored.to_be_bytes();
            let test = |difference: u32| {
                let row = record(&bytes, &[(F, stored ^ difference, 5)], &[]);
                let result = score(&row, &map, &bytes, "95");
                let allowed = if difference == 0 {
                    kind != "R_MIPS_32"
                } else {
                    ops.contains(&opcode) && difference & !mask == 0
                };
                assert_eq!(
                    result["inside"],
                    if allowed { 5 } else { 0 },
                    "{kind} {opcode} {difference}"
                );
                assert_eq!(
                    result["inside_masked"],
                    if allowed && difference != 0 { 5 } else { 0 }
                );
                assert_eq!(
                    result["outside"]["relocation_unverified"],
                    if allowed { 0 } else { 5 }
                );
                assert_eq!(result["masked_changes_verdict"], allowed && difference != 0);
            };
            test(0);
            test(0x1234);
            if ops.contains(&opcode) {
                test(mask);
                for bit in 0..32 {
                    test(1 << bit);
                }
            }
        }
    }
}

#[test]
fn unstated_relocations_cannot_hide_a_call_or_hide_an_overlay() {
    // A call into ADDIU, ORI, LW, LUI or JAL can be a relocated target.
    // ANDI and BEQ have no such field. A missing word has no target at all.
    for (stored, change, excluded) in [
        (0x2484_0000, 0x3456, true),
        (0x3485_0000, 0x1234, true),
        (0x8c85_0000, 0x3456, true),
        (0x3c04_0000, 0x8012, true),
        (0x0c00_0000, 0x0155_5555, true),
        (0x3085_0000, 0x1234, false),
        (0x1085_0000, 0x0015_5555, false),
        (0x3485_0000, 0x0002_1234, false),
    ] {
        let bytes: Vec<u8> = [WORD, stored]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect();
        let actual = stored ^ change;
        let rows = [(F, WORD, 3), (F + 4, actual, 2)];
        let record = record(&bytes, &rows, &[(F + 4, actual)]);
        let result = score(&record, MAP, &bytes, "95");
        assert_eq!(result["inside"], if excluded { 0 } else { 3 });
        assert_eq!(result["outside"]["excluded"], if excluded { 3 } else { 0 });
        let stated = MAP.to_owned() + &relocation("R_MIPS_32", F + 4);
        assert_eq!(score(&record, &stated, &bytes, "95")["inside"], 0);
        let cut = score(&record, &stated, &bytes[..4], "95");
        assert_eq!(cut["inside"], 3);
        assert_eq!(cut["outside"]["relocation_unverified"], 2);
        assert_eq!(cut["verdict"], "unscored");
    }
}

#[test]
fn an_interior_call_only_excludes_the_overlay_that_supplies_it() {
    let other = MAP.replace("rom = 0", "rom = 48");
    let both = MAP.to_owned() + &other;
    let mut bytes = image();
    bytes.extend((0u32..12).flat_map(|n| (0x21 | (n + 1) << 11u32).to_be_bytes()));
    let mut rows = Vec::new();
    for i in 0..4 {
        rows.push((F + 4 * i, WORD + i, 10));
        rows.push((F + 4 * i, 0x21 | (i + 1) << 11, 3));
    }
    let a = (F + 8, WORD + 2);
    let b = (F + 8, 0x21 | 3 << 11);
    for (targets, inside, excluded) in [
        (vec![], 52, 0),
        (vec![a], 12, 1),
        (vec![b], 40, 1),
        (vec![a, b], 0, 2),
    ] {
        let result = score(&record(&bytes, &rows, &targets), &both, &bytes, "95");
        assert_eq!(result["inside"], inside);
        assert_eq!(result["outside"]["excluded"], 52 - inside);
        assert_eq!(result["functions"]["excluded"], excluded);
        assert_eq!(result["functions"]["reached"], 2);
    }
    let result = score(&record(&bytes, &rows, &[a]), &MAP.repeat(2), &bytes, "95");
    assert_eq!(result["outside"]["excluded"], 40);
    assert_eq!(result["outside"]["other_bytes"], 12);
    assert_eq!(result["functions"]["excluded"], 2);
    // A relocation in one section cannot provide masked credit in another.
    let off = MAP.replace("size = 16 },", "size = 0 },") + &relocation("R_MIPS_LO16", F);
    let row = record(&bytes, &[(F, WORD + 2, 1)], &[]);
    assert_eq!(score(&row, &(off + MAP), &bytes, "95")["inside"], 0);
    assert_eq!(
        score(
            &row,
            &(MAP.to_owned() + &relocation("R_MIPS_LO16", F)),
            &bytes,
            "95"
        )["inside"],
        1
    );
}

#[test]
fn image_tail_sizes_and_large_outside_ranges() {
    let bytes = image();
    let data = mixed();
    for cut in [24, 25, 26, 27] {
        assert_eq!(score(&data, MAP, &bytes[..cut], "95")["inside"], 50);
    }
    for blank in [
        MAP.replace("rom = 0\n", ""),
        MAP.replace("rom = 0", "rom = 4294967280"),
        "section = []".into(),
    ] {
        assert_eq!(score(&data, &blank, &bytes, "95")["inside"], 0);
    }
    let mixed = MAP.replace(
        "vram = 0x80001010, size = 16",
        "vram = 0x80001010, size = 0",
    );
    assert_eq!(
        score(&data, &mixed, &bytes, "95")["functions"]["smallest_bytes"],
        0
    );
    assert_eq!(
        score(&data, &mixed, &bytes, "95")["functions"]["median_bytes"],
        16
    );
    let four = mixed.replace(
        "functions = [",
        "functions = [{name = 'empty', vram = 0x80001010, size = 0},",
    );
    assert_eq!(
        score(&data, &four, &bytes, "95")["functions"]["median_bytes"],
        0
    );

    let run = record(
        &bytes,
        &[
            (F, WORD, 2),
            (H, OTHER, 3),
            (H + 4, OTHER, 9),
            (FAR, OTHER, 7),
            (FAR + 4, OTHER, 2),
            (FAR + 4, OTHER + 1, 1),
            (FAR + 12, OTHER, 1),
        ],
        &[],
    );
    let run = RetireRecord::parse(run.to_string().as_bytes()).unwrap();
    let map = CodeMap::parse(MAP.as_bytes()).unwrap();
    let (verdict, report) = measure(&run, &map, &bytes, "95", 2, false).unwrap();
    assert_eq!(verdict, Verdict::Fail);
    assert_eq!(
        report["largest_outside"],
        json!([
            {"start":"0x80001020","end":"0x80001028","retired":12,"reason":"other_bytes"},
            {"start":"0x80002000","end":"0x80002008","retired":10,"reason":"uncovered"}
        ])
    );
}

#[test]
fn reject_bad_record_fields_totals_and_order() {
    let bad = |doc: Value| {
        assert!(
            RetireRecord::parse(doc.to_string().as_bytes()).is_err(),
            "{doc}"
        )
    };
    for (field, value) in [
        ("format", json!("pinch64-code-record")),
        ("version", json!(0)),
        ("version", json!(3)),
        ("version", json!(true)),
        ("cartridge_sha256", json!("A".repeat(64))),
        ("from_request", json!(-1)),
        ("requests", json!(4294967296u64)),
        ("retired", json!(70.0)),
        ("retired", json!(71)),
        ("idle_skipped", json!("none")),
        ("idle_skipped", json!(null)),
        ("instructions", json!({})),
        ("instructions", json!([[F, WORD]])),
        ("instructions", json!([[F + 2, WORD, 70]])),
        ("instructions", json!([[4294967296u64, WORD, 70]])),
        ("instructions", json!([[F, true, 70]])),
        ("instructions", json!([[F, WORD, 70], [G, WORD, 0]])),
        ("instructions", json!([[G, WORD, 35], [F, WORD, 35]])),
        ("instructions", json!([[F, WORD, 35], [F, WORD, 35]])),
        ("call_targets", json!(null)),
        ("call_targets", json!([[F, WORD, 1]])),
        ("call_targets", json!([[G, WORD + 4], [F, WORD]])),
        ("call_targets", json!([[F + 4, WORD]])),
        ("call_targets", json!([[F, WORD], [F, WORD]])),
    ] {
        let mut doc = mixed();
        doc[field] = value;
        bad(doc);
    }
    for places in [
        json!(null),
        json!([[G]]),
        json!([[G, 0], [H, 2]]),
        json!([[-4, 2]]),
        json!([[G, 1], [G, 1]]),
        json!([[G, 1]]),
        json!([[G, 3]]),
        json!([[G + 4, 1], [G, 1]]),
        json!([[G, 2, 0]]),
        json!([[G + 2, 2]]),
    ] {
        let mut doc = mixed();
        doc["version"] = json!(2);
        doc["idle_skipped"] = json!(2);
        doc["idle"] = places;
        bad(doc);
    }
    let mut overflow = mixed();
    overflow["instructions"] = json!([[F, WORD, u64::MAX], [G, WORD, 71]]);
    bad(overflow);
    let empty = record(&image(), &[], &[]);
    let valid = RetireRecord::parse(empty.to_string().as_bytes()).unwrap();
    assert!(
        measure(
            &valid,
            &CodeMap::parse(MAP.as_bytes()).unwrap(),
            &image(),
            "95",
            0,
            false
        )
        .is_err()
    );
}

#[test]
fn refuse_malformed_or_overlapping_maps_and_wrapped_functions() {
    for bytes in [
        &b"\xff"[..],
        b"[[section]\n",
        b"",
        b"[section]\nname = 'private'\n",
        b"section = [1]\n",
    ] {
        assert!(CodeMap::parse(bytes).is_err());
    }
    let relocated = MAP.to_owned() + &relocation("R_MIPS_HI16", F);
    for (from, to) in [
        ("name = \"private_main\"\n", ""),
        ("vram = 0x80001000\n", ""),
        ("size = 48", "size = -1"),
        ("rom = 0", "rom = 4294967296"),
        ("rom = 0", "rom = 'none'"),
        ("rom = 0", "rom = 2"),
        ("functions = [", "omitted = ["),
        ("name = \"private_g\", ", ""),
        ("vram = 0x80001010, ", ""),
        ("size = 16", "size = true"),
        ("size = 16", "size = 14"),
        ("size = 16", "size = 20"),
        ("0x80001010", "0x80001012"),
        ("0x80001010", "0x80001000"),
        ("0x80001010", "0x8000100C"),
        ("0x80001020", "0x80001024"),
        ("0x80001010", "0x80000FFC"),
        ("R_MIPS_HI16", "R_MIPS_NONE"),
        ("target_vram = 0", ""),
        ("type = 'R_MIPS_HI16'", ""),
    ] {
        let text = relocated.replace(from, to);
        assert_ne!(text, relocated);
        assert!(CodeMap::parse(text.as_bytes()).is_err(), "{text}");
    }
    for kind in ["R_MIPS_HI16", "R_MIPS_LO16"] {
        assert!(CodeMap::parse((relocated.clone() + &relocation(kind, F)).as_bytes()).is_err());
    }
    // A native Function rejects a whole plan line wrapping the address space.
    let last = "[[section]]\nname='x'\nvram=0xfffffffc\nrom=0\nsize=8\nfunctions=[{name='f',vram=0xfffffffc,size=8}]";
    assert!(CodeMap::parse(last.as_bytes()).is_err());
    assert!(CodeMap::parse(last.replace("size=8", "size=4").as_bytes()).is_ok());
}
