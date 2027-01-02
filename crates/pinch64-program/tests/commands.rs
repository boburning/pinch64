// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_program::{CodeMap, LIMIT, derive_image, digest, parse_json, read_input};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

#[path = "support/plan.rs"]
mod plan;
use plan::{MAP, image};

fn run(dir: &Path, args: &[&str], status: i32) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_pinch64-program"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let errors = String::from_utf8(result.stderr).unwrap();
    let output = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        result.status.code(),
        Some(status),
        "{args:?}: {output}, {errors}"
    );
    for private in [dir.to_str().unwrap(), "secret", "panicked"] {
        assert!(
            !output.contains(private) && !errors.contains(private),
            "private data on stdout or stderr"
        );
    }
    if status == 2 {
        assert!(output.is_empty() && !errors.is_empty());
        Value::String(errors)
    } else {
        assert!(errors.is_empty());
        serde_json::from_str(&output).unwrap()
    }
}

#[test]
fn plan_letters_counts_and_preservation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let plan = root.join("secret plan");
    let command = ["native-plan", "secret map", "secret image", "secret plan"];
    fs::write(
        root.join("secret map"),
        MAP.replace("size = 0x10", "size = 0x11"),
    )
    .unwrap();
    fs::write(root.join("secret image"), image()).unwrap();
    run(root, &command, 2);
    assert!(!plan.exists());
    fs::write(root.join("secret map"), MAP).unwrap();
    for magic in [[0x37, 0x80, 0x40, 0x12], [0x40, 0x12, 0x37, 0x80]] {
        fs::write(root.join("secret image"), magic).unwrap();
        run(root, &command, 2);
        assert!(!plan.exists());
    }
    fs::write(root.join("secret image"), image()).unwrap();
    assert_eq!(
        run(root, &command, 0),
        json!({"functions":3,"words":7,"outside_image":1})
    );
    // The NOP at offset 16 has no low immediate. A data relocation on
    // the second NOP explicitly leaves all of that word open.
    assert_eq!(
        fs::read_to_string(&plan).unwrap(),
        "80000400 3c088001h,25081234h,0c004000j,00000000\n80000410 03e00008,00000000x\n80000410 03e00008\n"
    );
    fs::write(&plan, b"prior").unwrap();
    run(root, &command, 2);
    assert_eq!(fs::read(plan).unwrap(), b"prior");
    let bytes: Vec<_> = [
        0x80371240u32,
        0x25081234,
        0x3c088001,
        0x11090004,
        0x8d090010,
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let (text, summary) = CodeMap::parse(MAP.as_bytes())
        .unwrap()
        .plan(&bytes)
        .unwrap();
    assert_eq!(text, "80000400 25081234,3c088001,11090004,8d090010h\n");
    assert_eq!(summary, json!({"functions":1,"words":4,"outside_image":3}));
}

#[test]
fn raw_cartridges_can_exceed_the_derived_image_limit() {
    use pinch64_artifacts::cartridge::MAX_BYTES;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("record"), []).unwrap();
    fs::write(root.join("map"), MAP).unwrap();
    let path = root.join("secret cart");
    fs::write(&path, image()).unwrap();
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(LIMIT as u64 + 4).unwrap();
    let origin = ["code-origin", "record", "secret cart"];
    let plan = ["native-plan", "map", "secret cart", "plan"];
    let report = run(root, &origin, 0);
    assert_eq!(report["loads"], 0);
    assert_eq!(report["lines"], 0);
    assert_eq!(run(root, &plan, 0)["functions"], 4);
    fs::remove_file(root.join("plan")).unwrap();
    let derive = ["derived-image", "--out", "joined", "secret cart", "record"];
    assert!(
        run(root, &derive, 2)
            .as_str()
            .unwrap()
            .contains("larger than")
    );
    file.set_len(MAX_BYTES as u64 + 4).unwrap();
    for command in [&origin[..], &plan] {
        assert!(
            run(root, command, 2)
                .as_str()
                .unwrap()
                .contains("larger than")
        );
    }
    assert!(!root.join("plan").exists());
}

#[test]
fn identical_lines_coalesce_but_versions_keep_input_order() {
    let rows = ["rom = 4", "rom = 4", "rom = 8", ""];
    let map: String = rows.iter().map(|rom| format!(
        "[[section]]\nname='f'\n{rom}\nvram=0x80001000\nsize=4\nfunctions=[{{name='f',vram=0x80001000,size=4}}]\n")).collect();
    let (text, counts) = CodeMap::parse(map.as_bytes())
        .unwrap()
        .plan(&image())
        .unwrap();
    assert_eq!(text, "80001000 3c088001\n80001000 25081234\n");
    assert_eq!(counts, json!({"functions":2,"words":2,"outside_image":1}));
}

#[test]
fn derive_orders_dumps_without_padding_and_only_publishes_a_new_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let bytes = image();
    let cart = &bytes[..16];
    let first = &[100, 101, 102, 103, 104, 105, 106, 107][..];
    let second = &[200, 201, 202, 203][..];
    let whole = [cart, first, second].concat();
    fs::write(root.join("secret image"), cart).unwrap();
    fs::write(root.join("secret first"), first).unwrap();
    let args = [
        "derived-image",
        "--out",
        "secret derived",
        "secret image",
        "secret first",
        "secret second",
    ];
    let destination = root.join("secret derived");
    run(root, &args, 2);
    assert!(!destination.exists());
    fs::write(root.join("secret second"), second).unwrap();
    assert_eq!(
        run(root, &args, 0),
        json!({
            "format":"pinch64-derived-image","version":1,"cartridge":{"offset":0,"bytes":16,"sha256":digest(cart)},
            "parts":[{"offset":16,"bytes":8,"sha256":digest(first)},{"offset":24,"bytes":4,"sha256":digest(second)}],
            "bytes":28,"sha256":digest(&whole)
        })
    );
    assert_eq!(fs::read(&destination).unwrap(), whole);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&destination).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    run(root, &args, 2);
    assert_ne!(derive_image(cart, &[second, first]).unwrap().0, whole);
    for (source, dumps) in [
        (cart, vec![]),
        (&[], vec![first]),
        (&cart[..15], vec![first]),
        (cart, vec![&[]]),
        (cart, vec![&first[..7]]),
        (&[0x37, 0x80, 0x40, 0x12], vec![first]),
        (&[0x40, 0x12, 0x37, 0x80], vec![second]),
    ] {
        assert!(derive_image(source, &dumps).is_err());
    }
    assert!(derive_image(cart, &[vec![0; LIMIT]]).is_err());
    assert!(read_input(&destination, whole.len() - 1).is_err());
    assert!(read_input(root, LIMIT).is_err());
}

#[test]
fn status_and_diagnostics_are_private() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let map = root.join("secret map");
    let record = root.join("secret record");
    let picture = root.join("secret image");
    let args = ["map-share", "secret record", "secret map", "secret image"];
    for bad in [
        vec!["--secret"],
        vec!["map-share", "--secret-option"],
        vec!["map-share", "secret", "secret"],
        vec![
            "map-share",
            "--ranges",
            "10000",
            "secret",
            "secret",
            "secret",
        ],
    ] {
        run(root, &bad, 2);
    }
    run(root, &args, 2);
    fs::write(&map, MAP).unwrap();
    fs::write(&picture, image()).unwrap();
    let doc = json!({"format":"pinch64-retire-record","version":1,"from_request":0,"requests":1,
        "cartridge_sha256":digest(&image()),"retired":10,"idle_skipped":0,
        "instructions":[[0x80000400u32,0x3c088001,9],[0x80004400u32,7,1]],"call_targets":[]});
    fs::write(
        &record,
        format!(r#"{{"version":1,{}"#, &doc.to_string()[1..]),
    )
    .unwrap();
    assert_eq!(run(root, &args, 2), "record: a member is given twice\n");
    fs::write(&record, doc.to_string()).unwrap();
    let failed = run(root, &args, 1);
    assert_eq!(failed["verdict"], "fail");
    for private in ["8000", "2147", &digest(&image())] {
        assert!(!failed.to_string().contains(private));
    }
    let mut requested = args.to_vec();
    requested.extend(["--ranges", "1", "--threshold", "90"]);
    assert_eq!(
        run(root, &requested, 0)["largest_outside"],
        json!([{"start":"0x80004400","end":"0x80004404","reason":"uncovered","retired":1}])
    );
    let mut other = image();
    other.push(0);
    fs::write(&picture, other).unwrap();
    assert_eq!(run(root, &requested, 3)["verdict"], "unscored");
    requested.push("--derived-image");
    assert_eq!(run(root, &requested, 0)["image"], "derived, unverified");
    fs::write(map, "section = 'secret symbol'").unwrap();
    run(root, &args, 2);
    for invalid in [
        r#"{"a":[{"x":1,"x":2}]}"#,
        r#"{}{}"#,
        "NaN",
        "[Infinity]",
        "1e999",
    ] {
        assert!(parse_json(invalid.as_bytes()).is_err());
    }
}

#[test]
fn a_carried_cheat_file_is_new_and_reports_what_was_left_out() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let command = [
        "carry",
        "--out",
        "secret out",
        "secret first",
        "secret second",
        "secret cheats",
    ];
    // Words that occur once, and a return, align at the same place.
    let mut memory: Vec<u8> = (1..=64_u32)
        .flat_map(|word| (word * 0x0001_0203).to_be_bytes())
        .collect();
    memory[128..132].copy_from_slice(&0x03e0_0008_u32.to_be_bytes());
    fs::write(root.join("secret first"), &memory).unwrap();
    fs::write(root.join("secret second"), &memory).unwrap();
    fs::write(
        root.join("secret cheats"),
        b"[Caf\xe9]\n80000010 0001\n[Gone]\n80001000 0001\n",
    )
    .unwrap();
    let report = run(root, &command, 0);
    assert_eq!(report["format"], "pinch64-carry");
    assert_eq!(report["cheats_carried"], 1);
    assert_eq!(report["cheats_left_out"], 1);
    let out = fs::read_to_string(root.join("secret out")).unwrap();
    assert_eq!(out, "[Caf\u{fffd}]\n80000010 0001\n");
    // Never over an existing file.
    run(root, &command, 2);
    assert_eq!(fs::read_to_string(root.join("secret out")).unwrap(), out);
    fs::remove_file(root.join("secret out")).unwrap();
    fs::write(root.join("secret second"), &memory[1..]).unwrap();
    run(root, &command, 2);
    assert!(!root.join("secret out").exists());
}

#[test]
fn a_carried_code_map_is_new_and_reports_what_was_left_out() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let command = [
        "carry-map",
        "--out",
        "secret out",
        "secret first",
        "secret second",
        "secret map",
    ];
    // One function of 32 words, 64 words further on in the second version.
    let mut function: Vec<u8> = (1..=30_u32)
        .flat_map(|word| (0x3085_0000 | word).to_be_bytes())
        .collect();
    function.extend([0x03, 0xe0, 0, 8, 0, 0, 0, 0]);
    let memory = |at: usize| {
        let mut memory = vec![0; 0x1000];
        memory[at..at + 128].copy_from_slice(&function);
        // Another function returns right before it.
        memory[at - 8..at].copy_from_slice(&function[120..]);
        memory
    };
    fs::write(root.join("secret first"), memory(0x100)).unwrap();
    fs::write(root.join("secret second"), memory(0x200)).unwrap();
    let map = "[[section]]\nname='s'\nvram=0x80000000\nsize=0x1000\nfunctions=[\
        {name='one',vram=0x80000100,size=128},{name='none',vram=0x80000800,size=8}]\n";
    fs::write(root.join("secret map"), map).unwrap();
    let report = run(root, &command, 0);
    assert_eq!(report["format"], "pinch64-carry-map");
    assert_eq!(report["functions"], 2);
    assert_eq!(report["alike"], 1);
    assert_eq!(report["list"][0]["to"], 0x8000_0200_u32);
    let out = fs::read_to_string(root.join("secret out")).unwrap();
    assert!(out.contains("{ name = \"one\", vram = 0x80000200, size = 0x80 }"));
    // Never over an existing file.
    run(root, &command, 2);
    assert_eq!(fs::read_to_string(root.join("secret out")).unwrap(), out);
}
