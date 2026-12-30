// SPDX-License-Identifier: GPL-3.0-or-later

//! Authored cache fills, independent of both the engine and the PI observer.

use pinch64_program::code_origin;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fmt::Write as _, fs, process::Command, sync::LazyLock};

const ROM: u32 = 0x1000_0000;
const CPU: [u8; 32] = [0xee; 32];
static IMAGE: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let mut image = vec![0x80, 0x37, 0x12, 0x40];
    for n in 0..256u32 {
        image.extend_from_slice(&Sha256::digest(n.to_be_bytes()));
    }
    image
});

fn address(pc: u32) -> String {
    format!("0x{pc:08X}")
}

fn load(ticks: u64, offset: u32, dram: u32, length: u32) -> Value {
    json!({"load":{"ticks":ticks,"cartridge":address(ROM+offset),"dram":address(dram),"length":length}})
}

fn read(pc: u32, offset: u32, length: u32) -> Value {
    json!({"read":{"ticks":12,"pc":address(pc),"cartridge":address(ROM+offset),"length":length}})
}

fn line(ticks: u64, physical: u32, bytes: &[u8]) -> Value {
    let mut text = String::new();
    for b in bytes {
        write!(text, "{b:02x}").unwrap();
    }
    json!({"line":{"ticks":ticks,"physical":address(physical),"bytes":text}})
}

fn stored(pc: u32, bytes: &[u8], stores: Vec<Value>) -> Value {
    let mut entry = line(20, pc, bytes);
    entry["line"]["stores"] = Value::Array(stores);
    entry
}

fn tagged(pc: u32, bytes: &[u8], offsets: Vec<Value>) -> Value {
    let mut entry = stored(pc, bytes, vec![Value::Null; 8]);
    entry["line"]["rom"] = Value::Array(offsets);
    entry
}

fn record(entries: &[Value]) -> Vec<u8> {
    let mut file = Vec::new();
    for event in entries {
        serde_json::to_writer(&mut file, event).unwrap();
        file.extend_from_slice(b"\r\n");
    }
    file
}

fn report(entries: &[Value]) -> Value {
    let value = code_origin(&record(entries)[..], &IMAGE, 0x100).unwrap();
    for key in ["line", "load"] {
        assert_eq!(
            value[format!("{key}s")],
            entries.iter().filter(|e| e.get(key).is_some()).count()
        );
    }
    let total = value["classes"]
        .as_object()
        .unwrap()
        .values()
        .map(|n| n.as_u64().unwrap())
        .sum::<u64>();
    assert_eq!(value["lines"], total);
    value
}

#[test]
fn the_latest_load_at_or_before_a_fetch_wins_per_byte() {
    let i = &*IMAGE;
    // Two patches at the same tick. The latter changes the rightmost
    // eight bytes of the first line but leaves the second alone.
    let first = [&i[0x200..0x210], &i[0x900..0x908], &i[0x600..0x608]].concat();
    let second = [&i[0x910..0x918], &i[0x228..0x240]].concat();
    let mut save = load(30, 0, 0x410, 24);
    save["load"]["cartridge"] = json!("0x08000000");
    let entries = [
        save,
        load(10, 0x200, 0x400, 64),
        load(20, 0x900, 0x410, 24),
        load(20, 0x600, 0x418, 8),
        line(30, 0x420, &second),
        line(20, 0x400, &first),
        line(20, 0x420, &second),
        line(19, 0x400, &i[0x200..0x220]),
        line(19, 0x400, &first),
        line(9, 0x400, &i[0x200..0x220]),
        line(10, ROM, &CPU),
    ];
    assert_eq!(
        report(&entries),
        json!({
            "loads":4,"lines":7,"classes":{
                "loaded_verbatim":3,"loaded_differs":1,"partly_loaded":1,
                "image_elsewhere":1,"not_in_image":0,"cartridge_direct":1,
            }
        })
    );
    let joined = [&i[0x500..0x510], &i[0x300..0x310]].concat();
    assert_eq!(
        report(&[
            load(1, 0x300, 0x410, 16),
            load(2, 0x500, 0x400, 16),
            line(3, 0x400, &joined)
        ])["classes"]["loaded_verbatim"],
        1
    );
}

#[test]
fn small_descending_writes_and_a_later_full_replacement() {
    let mut entries = vec![load(1, 0x200, 0x400, 256)];
    for n in (0..256).step_by(8).rev() {
        entries.push(load(2, 0x900 + n, 0x400 + n, 4));
    }
    let mut mixed = Vec::new();
    for n in (64..96).step_by(8) {
        mixed.extend_from_slice(&IMAGE[0x900 + n..0x904 + n]);
        mixed.extend_from_slice(&IMAGE[0x204 + n..0x208 + n]);
    }
    assert_eq!(report(&entries)["lines"], 0);
    entries.extend([
        line(2, 0x440, &mixed),
        load(3, 0x1100, 0x400, 256),
        line(3, 0x440, &IMAGE[0x1140..0x1160]),
        load(4, 0x100, 0x458, 8),
        line(4, 0x440, &CPU),
    ]);
    let classes = &report(&entries)["classes"];
    assert_eq!(classes["loaded_verbatim"], 2);
    assert_eq!(classes["loaded_differs"], 1);
}

#[test]
fn odd_lengths_round_only_at_full_buffers_and_row_crossings() {
    for (dram, length, round) in [
        (0x400, 0x7d, 0),
        (0x400, 0x7f, 1),
        (0x400, 0x81, 1),
        (0x7c0, 0x41, 1),
    ] {
        let pc = (dram + length) & !31;
        let from = (pc - dram) as usize;
        let end = (length + round) as usize;
        let data = [&IMAGE[from..end], &IMAGE[0x200 + end - from..0x220]].concat();
        let entries = [
            load(1, 0x200, pc, 32),
            load(2, 0, dram, length),
            line(3, pc, &data),
        ];
        assert_eq!(
            report(&entries)["classes"]["loaded_verbatim"],
            1,
            "{length}"
        );
    }
}

#[test]
fn an_invalid_source_obscures_old_bytes_including_unaligned_tails() {
    let end = IMAGE.len() - 32;
    let base = load(1, end as u32, 0x800, 32);
    let fill = line(2, 0x800, &IMAGE[end..]);
    assert_eq!(
        report(&[base.clone(), fill.clone()])["classes"]["loaded_verbatim"],
        1
    );
    for (patch, class) in [
        (load(2, 0x600, 0x7fc, 4), "partly_loaded"),
        (load(2, 0x600, 0x7ff, 32), "image_elsewhere"),
        (load(2, end as u32 + 1, 0x800, 32), "image_elsewhere"),
    ] {
        assert_eq!(
            report(&[base.clone(), patch, fill.clone()])["classes"][class],
            1
        );
    }
}

#[test]
fn uncovered_lines_include_repeats_and_only_word_aligned_matches() {
    let mut entries = Vec::new();
    for start in (0..4096).step_by(4) {
        for shift in 0..=1 {
            entries.push(line(
                1,
                32 * entries.len() as u32,
                &IMAGE[start + shift..start + shift + 32],
            ));
        }
    }
    entries.extend([
        line(1, 0x20000, &IMAGE[IMAGE.len() - 32..]),
        line(1, 0x20020, &IMAGE[..32]),
        line(1, 0x20040, &IMAGE[1..33]),
        line(1, 0x20060, &CPU),
    ]);
    let classes = &report(&entries)["classes"];
    assert_eq!(classes["image_elsewhere"], 1026);
    assert_eq!(classes["not_in_image"], 1026);
}

fn stores(pc: u32) -> Vec<Value> {
    vec![json!(address(pc)); 8]
}

#[test]
fn store_coverage_per_class_and_ranked_producers_are_independent_of_the_load() {
    let all = stores(0x80001000);
    let mut partial = all.clone();
    partial[0] = Value::Null;
    let entries = [
        load(10, 0x1000, 0x400, 0x100),
        stored(0x400, &CPU, all.clone()),
        stored(0x420, &IMAGE[0x1020..0x1040], stores(0x80002000)),
        stored(0x440, &CPU, partial.clone()),
        stored(0x2000, &CPU, all),
        stored(0x2060, &CPU, partial),
        stored(ROM, &IMAGE[..32], stores(0x80003000)),
        stored(0x2020, &IMAGE[0x40..0x60], stores(0x80000ff0)),
        stored(0x2040, &IMAGE[0x60..0x80], vec![Value::Null; 8]),
    ];
    let actual = report(&entries);
    assert_eq!(
        actual["classes"],
        json!({
            "loaded_verbatim":1,"loaded_differs":2,"partly_loaded":0,
            "image_elsewhere":2,"not_in_image":2,"cartridge_direct":1,
        })
    );
    assert_eq!(
        actual["stores"],
        json!({
            "written_lines":{"loaded_verbatim":1,"loaded_differs":1,"partly_loaded":0,
                "image_elsewhere":1,"not_in_image":1,"cartridge_direct":1},
            "words":54,
            "producers":[{"pc":"0x80001000","words":30},{"pc":"0x80000FF0","words":8},
                {"pc":"0x80002000","words":8},{"pc":"0x80003000","words":8}],
        })
    );
    assert!(actual.get("rom").is_none());
}

fn offsets(first: u32) -> Vec<Value> {
    (0..8)
        .map(|i| json!(address(ROM + first + i * 4)))
        .collect()
}

#[test]
fn a_version_requires_a_single_complete_fill_at_the_same_address_with_identical_bytes() {
    let data = &IMAGE[0x40..0x60];
    let all = offsets(0x40);
    let missing = |word: usize| {
        let mut partial = all.clone();
        partial[word] = Value::Null;
        partial
    };
    let mut first = vec![Value::Null; 8];
    first[0] = json!(address(ROM));
    let mut entries = [
        tagged(0x400, data, missing(0)),
        tagged(0x400, data, missing(7)),
        tagged(0x420, data, all.clone()),
        tagged(0x420, data, all),
        tagged(0x420, data, vec![Value::Null; 8]),
        tagged(0x420, &IMAGE[..32], first),
        tagged(0x420, &IMAGE[..32], offsets(0)),
    ];
    entries[3]["line"]["stores"] = Value::Array(stores(0x80001000));
    for _ in 0..2 {
        assert_eq!(
            report(&entries)["rom"],
            json!({
                "words":39,"complete_lines":3,"partial_lines":3,"versions":3,"image_versions":2
            })
        );
        entries.reverse();
    }
}

#[test]
fn each_rom_word_is_checked_at_its_own_address() {
    let places = [IMAGE.len() - 4, 0x102, 0x20, 0, 0x80, 0x84, 0x88, 0x8c];
    let bytes = places.map(|i| &IMAGE[i..i + 4]).concat();
    let names = places.map(|i| json!(address(ROM + i as u32))).to_vec();
    let mut event = tagged(0x400, &bytes, names);
    assert_eq!(report(&[event.clone()])["rom"]["image_versions"], 1);
    event["line"]["rom"][0] = Value::Null;
    let mut altered = IMAGE.clone();
    altered[places[0]] ^= 1;
    let data = record(&[event]);
    assert_eq!(
        code_origin(&data[..], &altered, 0).unwrap()["rom"]["words"],
        7
    );
    altered[places[1]] ^= 1;
    assert!(
        code_origin(&data[..], &altered, 0)
            .unwrap_err()
            .to_string()
            .contains("match")
    );
}

#[test]
fn stores_and_reads_group_by_pc_distance_and_cart_extents_merge_across_pcs() {
    let mut paired = stores(0x80001000);
    paired[6..].fill(json!("0x80001080"));
    let entries = [
        stored(0x400, &CPU, paired),
        stored(0x420, &CPU, stores(0x80009000)),
        read(0x80000f00, 0x1000, 16),
        read(0x80001040, 0x1008, 32),
        read(0x80001180, 0x1040, 8),
        read(0x80000efc, 0x1000, 128),
        read(0x80005000, 0x800, 16),
    ];
    assert_eq!(
        report(&entries)["inputs"],
        json!({
            "window":256,"reads":5,"read_pcs":5,"span_bytes":144,
            "routines":[
                {"store_pcs":["0x80001000","0x80001080"],"words":8,
                    "read_pcs":["0x80000F00","0x80001040","0x80001180"],
                    "span_bytes":48,"extents":[{"cartridge":"0x10001000","length":40},
                        {"cartridge":"0x10001040","length":8}]},
                {"store_pcs":["0x80009000"],"words":8,"read_pcs":[],"span_bytes":0,"extents":[]}
            ]
        })
    );
    let smaller = code_origin(&record(&entries)[..], &IMAGE, 0x40).unwrap();
    let groups = smaller["inputs"]["routines"].as_array().unwrap();
    assert_eq!(groups.len(), 3);
    for (group, words) in groups.iter().zip([8, 6, 2]) {
        assert_eq!(group["words"], words);
        assert_eq!(
            group["read_pcs"],
            if words == 8 {
                json!([])
            } else {
                json!(["0x80001040"])
            }
        );
    }
}

#[test]
fn reject_invalid_or_inconsistent_observations() {
    let valid = tagged(0x400, &IMAGE[..32], offsets(0));
    let legacy = stored(0x420, &CPU, stores(12));
    let plain = line(1, 0x420, &CPU);
    let reads = read(0x80004000, 0x400, 8);
    for events in [
        vec![reads.clone()],
        vec![reads.clone(), plain.clone()],
        vec![legacy.clone(), plain],
        vec![legacy.clone(), valid.clone()],
        vec![valid.clone(), legacy.clone()],
        vec![legacy, read(3, 0x400, 0)],
        vec![line(1, 0, &CPU[..4])],
    ] {
        assert!(code_origin(&record(&events)[..], &IMAGE, 0).is_err());
    }
    let invalid = |field: &str, value: Value| {
        let mut bad = valid.clone();
        bad["line"][field] = value;
        assert!(
            code_origin(&record(&[bad])[..], &IMAGE, 0).is_err(),
            "{field}"
        );
    };
    for value in [
        Value::Null,
        json!({}),
        json!([null]),
        json!(vec![1; 8]),
        json!(vec![Value::Null; 9]),
    ] {
        invalid("stores", value.clone());
        invalid("rom", value);
    }
    for name in [
        "0x1000_0000",
        "0x0FFFFFFF",
        "0x1FC00000",
        "0x10002001",
        "unknown",
    ] {
        invalid("rom", json!(vec![name; 8]));
    }
    for name in ["0x100000000", "0x401"] {
        invalid("physical", json!(name));
    }
    invalid("stores", json!(vec!["0x100000000"; 8]));
    invalid("ticks", json!(false));
    let mut bad = valid.clone();
    bad["line"].as_object_mut().unwrap().remove("stores");
    assert!(code_origin(&record(&[bad])[..], &IMAGE, 0).is_err());
    for mut second in [load(1, 0, 0, 32), reads] {
        second["line"] = valid["line"].clone();
        let err = code_origin(&record(&[valid.clone(), second])[..], &IMAGE, 0).unwrap_err();
        assert!(err.to_string().contains("record line 2"));
    }
}

#[test]
fn command_reads_hex_windows_and_refuses_ambiguous_or_private_input() {
    let root = tempfile::tempdir().unwrap();
    let image = root.path().join("PRIVATE image.z64");
    let input = root.path().join("PRIVATE record.jsonl");
    let run = |window: &str| {
        Command::new(env!("CARGO_BIN_EXE_pinch64-program"))
            .arg("code-origin")
            .arg(&input)
            .arg(&image)
            .args(["--window", window])
            .output()
            .unwrap()
    };
    fs::write(&image, &*IMAGE).unwrap();
    fs::write(&input, record(&[stored(0x420, &CPU, stores(0))])).unwrap();
    for text in ["0x40", "0b1000000", "0o100", "64"] {
        let out = run(text);
        assert!(out.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["inputs"]["window"],
            64
        );
    }
    assert_eq!(run("-1").status.code(), Some(2));
    fs::write(&input, br#"{"load":{},"load":{"PRIVATE":true}}"#).unwrap();
    let failure = run("0");
    assert_eq!(failure.status.code(), Some(2));
    assert!(failure.stdout.is_empty());
    let err = String::from_utf8(failure.stderr).unwrap();
    assert!(err.contains("record line 1") && !err.contains("PRIVATE"));
    fs::write(&image, b"\x37\x80\x40\x12").unwrap();
    assert!(String::from_utf8(run("0").stderr).unwrap().contains("z64"));
}
