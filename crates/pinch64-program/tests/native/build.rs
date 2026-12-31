// SPDX-License-Identifier: GPL-3.0-or-later

//! Inspect the generated libraries without loading their code.

use super::*;
use rustix::thread::{CpuSet, sched_getaffinity, sched_setaffinity};
use std::collections::BTreeMap;
use std::os::unix::fs::symlink;

const OUT: &str = "private build";
const BUILD: [&str; 3] = ["native-build", PLAN, OUT];

fn version(w: &Work) -> PathBuf {
    let dirs: Vec<_> = fs::read_dir(w.path(OUT))
        .unwrap()
        .map(|d| d.unwrap().path())
        .collect();
    assert_eq!(dirs.len(), 1);
    dirs.into_iter().next().unwrap()
}

fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files_here = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_here.extend(files(&path));
        } else {
            files_here.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    files_here
}

#[test]
#[ignore = "requires Linux research binary, clang and readelf"]
fn compile_the_planners_output_and_keep_both_variants() {
    let w = Work::new();
    w.put(CART, plan::image());
    w.put(MAP, plan::MAP);
    w.tool(&["native-plan", MAP, CART, PLAN]);
    let original = w.bytes(PLAN);
    assert_eq!(
        w.invoke(&BUILD),
        json!({"functions":3,"words":7,"mapped_functions":0,"left_out":0,"libraries":1})
    );
    assert_eq!(w.bytes(PLAN), original);
    private(&w.path(OUT));
    let version = version(&w);
    let name = version.file_name().unwrap().to_str().unwrap();
    hex(&json!(name));
    assert_eq!(fs::read(version.join("profile")).unwrap(), b"fast 6\n");
    let index = fs::read_to_string(version.join("index")).unwrap();
    let index: Vec<_> = index.lines().collect();
    let [plan_hash, stem] = index.as_slice() else {
        panic!()
    };
    assert_eq!(*plan_hash, digest(&original));
    let mut manifest = format!("{name}\n").into_bytes();
    manifest.extend(original);
    assert_eq!(*stem, digest(&manifest));
    let library = version.join(format!("{stem}.so"));
    manifest.extend(format!("{}\n", hash(&library)).into_bytes());
    assert_eq!(
        fs::read(version.join(format!("{stem}.functions"))).unwrap(),
        manifest
    );
    let readelf = Command::new("readelf")
        .args(["-W", "--dyn-syms"])
        .arg(library)
        .output()
        .unwrap();
    assert!(readelf.status.success());
    let symbols = String::from_utf8(readelf.stdout).unwrap();
    let mut exports = Vec::new();
    for line in symbols.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() >= 8 && fields[3..6] == ["FUNC", "GLOBAL", "DEFAULT"] && fields[6] != "UND"
        {
            exports.push(*fields.last().unwrap());
        }
    }
    exports.sort_unstable();
    assert_eq!(exports, ["F0", "F1", "F2"]);
    let before = files(&w.path(OUT));
    w.refused(&BUILD, 1);
    assert_eq!(files(&w.path(OUT)), before);
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn shared_parts_of_long_variants_are_compiled_once() {
    let w = Work::new();
    let prefix = format!("80001000 {}", "00000000x,".repeat(14 * 1024));
    w.put(PLAN, format!("{prefix}24020001\n{prefix}24020001h\n"));
    assert_eq!(
        w.invoke(&BUILD),
        json!({"functions":2,"words":28674,"mapped_functions":0,"left_out":0,"libraries":2})
    );
    let version = version(&w);
    let index = fs::read_to_string(version.join("index")).unwrap();
    let stems: Vec<_> = index.lines().skip(1).collect();
    assert_eq!(stems.len(), 2);
    assert_ne!(stems[0], stems[1]);
    let mut parts = Vec::new();
    for stem in stems {
        assert!(version.join(format!("{stem}.so")).is_file());
        let manifest = fs::read_to_string(version.join(format!("{stem}.functions"))).unwrap();
        let lines: Vec<_> = manifest.lines().collect();
        parts.extend(lines[1..lines.len() - 1].iter().map(|s| s.to_string()));
    }
    let words = "00000000x,".repeat(1024);
    let mut expected: Vec<_> = (0x8000_1000u32..0x8000_f000)
        .step_by(0x1000)
        .map(|pc| format!("{pc:08x} {}", words.trim_end_matches(',')))
        .collect();
    expected.extend([
        "8000f000 24020001".to_string(),
        "8000f000 24020001h".to_string(),
    ]);
    parts.sort_unstable();
    assert_eq!(parts, expected);
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn compile_whole_cached_or_mapped_functions() {
    let w = Work::new();
    w.put(
        PLAN,
        "00002ffc 24020001,03e00008,00000000\n9ffffffc 00000000,00000000\na0001000 24020001\na4000040 00000000\n7ffffffc 00000000\n80010000 24020001,1440fffe,24420001\n",
    );
    assert_eq!(
        w.invoke(&BUILD),
        json!({"functions":3,"words":7,"mapped_functions":1,"left_out":3,"left_out_by_reason":{"segment_crossing":1,"kseg1_outside_rdram":1,"kuseg_end":1},"libraries":1})
    );
    let manifests: Vec<_> = files(&w.path(OUT))
        .into_iter()
        .filter_map(|(path, bytes)| {
            (path.extension()? == "functions").then(|| String::from_utf8(bytes).unwrap())
        })
        .collect();
    assert_eq!(manifests.len(), 1);
    let lines: Vec<_> = manifests[0].lines().collect();
    assert_eq!(
        lines[1..lines.len() - 1],
        [
            "00002ffc 24020001",
            "00003000 03e00008,00000000",
            "a0001000 24020001",
            "80010000 24020001,1440fffe,24420001"
        ]
    );
}

#[test]
#[ignore = "requires Linux research binary"]
fn refuse_bad_input_before_building() {
    let w = Work::new();
    for text in [
        "",
        "b0001040 00000000",
        "80000002 00000000",
        "8000000 00000000",
        "80000000 +0000000",
        "80000000 0000000x",
        "fffffffc 00000000,00000000",
        "80000000 08000000h",
        "80000000 00000000\n80000004 24020001j",
    ] {
        w.put(PLAN, text);
        w.refused(&BUILD, 1);
        assert!(!w.path(OUT).exists());
    }
}

#[test]
#[ignore = "requires Linux research binary"]
fn refuse_an_existing_output_or_link() {
    let w = Work::new();
    w.put(PLAN, "80000000 00000000\n");
    fs::create_dir(w.path(OUT)).unwrap();
    w.refused(&BUILD, 1);
    fs::remove_dir(w.path(OUT)).unwrap();
    symlink(w.path(PLAN), w.path(OUT)).unwrap();
    w.refused(&BUILD, 1);
    assert!(w.path(OUT).is_symlink());
    assert_eq!(w.text(PLAN), "80000000 00000000\n");
}

fn fail(w: &Work) {
    w.mock_compiler();
    let mut cmd = w.hybrid(&BUILD);
    cmd.env("PATH", w.root()).env_remove("COMPILER");
    let error = w.check(&mut cmd, 1);
    assert!(error.as_str().unwrap().contains("17"), "{error}");
    assert!(w.path(OUT).is_dir());
    assert!(!files(&w.path(OUT)).keys().any(|p| p.ends_with("index")));
}

#[test]
#[ignore = "requires Linux research binary"]
fn failed_compile_cannot_publish_an_index() {
    let w = Work::new();
    w.put(PLAN, "80000000 00000000\n");
    fail(&w);
}

#[test]
#[ignore = "requires Linux research binary"]
fn a_failure_starts_no_further_compiler() {
    let w = Work::new();
    let words = words(&[0; 1000]);
    w.put(
        PLAN,
        (0..64)
            .map(|i| format!("{:08x} {words}\n", 0x8000_0000u32 + 0x8000 * i))
            .collect::<String>(),
    );
    // Eight batches on at most two processors. Constrain only this test
    // thread and its child. Restore the original mask even on panic.
    struct Restore(CpuSet);
    impl Drop for Restore {
        fn drop(&mut self) {
            sched_setaffinity(None, &self.0).unwrap();
        }
    }
    let original = Restore(sched_getaffinity(None).unwrap());
    let mut allowed = CpuSet::new();
    for cpu in (0..CpuSet::MAX_CPU)
        .filter(|&n| original.0.is_set(n))
        .take(2)
    {
        allowed.set(cpu);
    }
    sched_setaffinity(None, &allowed).unwrap();
    fail(&w);
    assert!((1..=2).contains(&w.text("starts").lines().count()));
}
