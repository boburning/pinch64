// SPDX-License-Identifier: GPL-3.0-or-later

//! A whole-route exact record establishes the initial placement. A later
//! indirect call, first seen in fallback, must be executable in isolation.

use super::*;
use pinch64_fixtures::program_vi;
use std::collections::BTreeSet;

const TARGET: u32 = 0x8001_0400;
const CALLEE: [u32; 10] = [
    0x2631_0001,
    0x2631_0002,
    0x2631_0003,
    0x2631_0004,
    0x2631_0005,
    0x2631_0006,
    0x2631_0007,
    0x2631_0008,
    0x03e0_0008,
    0x2631_0009,
];

/// Complement the function's words in RDRAM.
fn toggle() -> [u32; 10] {
    [
        0x3c0c_a001,
        0x358c_0400, // t4 = TARGET, uncached
        0x240d_0000 + CALLEE.len() as u32,
        0x8d8e_0000,
        0x01c0_7027,
        0xad8e_0000, // complement one word
        0x258c_0004,
        0x25ad_ffff,
        0x15a0_fffa,
        0,
    ]
}

/// `packed` stores the function's words complemented. The guest turns them
/// back in RDRAM before the countdown and hides them again after 12,288
/// calls, so neither the cartridge nor the final memory holds them.
pub(super) fn route(packed: bool) -> Vec<u32> {
    route_then(packed, &[0x1000_ffff, 0])
}

/// The packed guest continues with `tail` after it hides the code.
pub(super) fn route_then(packed: bool, tail: &[u32]) -> Vec<u32> {
    // Use the same kernel, four syscalls and RSP task. The first field
    // stops in a countdown, before any visit to the target through JALR.
    let mut code = guest();
    code.truncate(code.len() - compute().len());
    code.extend(program_vi(None));
    if packed {
        code.extend(toggle());
    }
    code.extend([
        0x2410_0000,
        0x2411_0000,
        0x2412_0000, // calls, sum, returns
        0x3c0a_8001,
        0x354a_0400, // t2 = TARGET
        0x3c13_0004,
        0x2673_ffff,
        0x1660_fffe,
        0, // count down from 2^18
        0x2610_0001,
        0x0140_f809,
        0,           // count a call, jalr ra,t2
        0x2652_0001, // count a return
    ]);
    if packed {
        code.extend([0x2641_d000, 0x1420_fffa, 0]); // repeat until the last call
        code.extend(toggle());
        code.extend(tail);
    } else {
        code.extend([0x1000_fffb, 0]); // repeat
    }
    let target = ((TARGET - ENTRY) / 4) as usize;
    assert!(code.len() < target);
    code.resize(target, 0);
    code.extend(CALLEE.map(|word| if packed { !word } else { word }));
    code
}

/// Run the command line with a private umask, set only for this child.
pub(super) fn invoke(w: &Work, bin: &Path, args: &[&str]) -> Value {
    let mut cmd = w.cmd(
        Path::new("/bin/sh"),
        &["-c", r#"umask 077; exec "$@""#, "sh"],
    );
    cmd.arg(bin).args(args);
    serde_json::from_slice(&w.output(&mut cmd, 0, 120).0).unwrap()
}

#[test]
#[ignore = "requires ordinary and Linux research binaries and clang"]
fn unpacked_function_rebuilt_from_the_memory_of_the_run() {
    let w = Work::new();
    w.put(CART, production(&route(true), ENTRY).0);
    let tool = |args: &[&str]| invoke(&w, Path::new(PROGRAM), args);
    let live = |args: &[&str]| {
        let run = ["cartridge", "run", CART, "--fields", "2"];
        invoke(&w, &sibling("pinch64-hybrid"), &[&run[..], args].concat())
    };
    invoke(
        &w,
        &sibling("pinch64"),
        &[
            "cartridge",
            "run",
            CART,
            "--fields",
            "1",
            "--format",
            "json",
            "--retire-record",
            "seed",
        ],
    );
    let build = ["map-build", "--no-sweep", CART, "seed", "--out"];
    tool(&[&build[..], &["old"]].concat());
    tool(&["native-plan", "old", CART, "before"]);
    let shallow = live(&[
        "--plan",
        "before",
        "--fallback-map",
        "old",
        "--fallback-record",
        "observations",
        "--fallback-memory",
        "memory",
    ]);
    private(&w.path("memory"));
    let memory = w.bytes("memory");
    let (rdram, earlier) = memory.split_at(4 << 20);
    assert_eq!(shallow["fallback"]["memory_sha256"], digest(&memory));
    let at = (TARGET & 0x1fff_ffff) as usize;
    let callee = CALLEE.map(u32::to_be_bytes).concat();
    let packed = CALLEE.map(|word| (!word).to_be_bytes()).concat();
    assert_eq!(rdram[at..at + callee.len()], packed);
    let holds = |bytes: &[u8]| bytes.windows(callee.len()).any(|part| part == callee);
    assert!(holds(earlier) && !holds(rdram) && !holds(&w.bytes(CART)));

    live(&[
        "--expansion-pak",
        "--plan",
        "before",
        "--fallback-map",
        "old",
        "--fallback-record",
        "more observations",
        "--fallback-memory",
        "more memory",
    ]);
    let more = w.bytes("more memory");
    assert!(more.len() > 8 << 20 && holds(&more[8 << 20..]));

    w.put("trusted run", shallow.to_string());
    let result = tool(
        &[
            &build[..],
            &["new", "--fallback-record", "observations", "trusted run"],
            &["--fallback-memory", "memory"],
        ]
        .concat(),
    );
    tool(&["derived-image", "--out", "whole", CART, "memory"]);
    assert_eq!(result["image_sha256"], hash(&w.path("whole")));
    tool(&["native-plan", "new", "whole", "after"]);
    let control = live(&[]);
    let full = live(&[
        "--plan",
        "after",
        "--fallback-map",
        "new",
        "--derived-image",
        "whole",
        "--fallback-record",
        "later",
    ]);
    assert_eq!(control["report"], shallow["report"]);
    assert_eq!(control["report"], full["report"]);
    let returns = n(&control["report"]["cpu"]["gpr"][18]);
    assert_eq!(returns, 12_288);
    let gain = CALLEE.len() as u64 * returns;
    assert!(n(&full["share"]["compiled"]) >= n(&shallow["share"]["compiled"]) + gain);

    // The next rebuild starts from the cartridge and joins the memory again.
    w.put("later run", full.to_string());
    tool(
        &[
            &build[..],
            &["newer", "--fallback-record", "observations", "trusted run"],
            &["--fallback-record", "later", "later run"],
            &["--fallback-memory", "memory"],
        ]
        .concat(),
    );
}

#[test]
#[ignore = "requires ordinary and Linux research binaries and clang"]
fn observed_function_rebuilt_and_executed() {
    let w = Work::new();
    let (rom, offset) = production(&route(false), ENTRY);
    w.put(CART, rom);
    let ordinary = sibling("pinch64");
    let hybrid = sibling("pinch64-hybrid");
    let invoke = |bin: &Path, args: &[&str]| invoke(&w, bin, args);
    let tool = |args: &[&str]| invoke(Path::new(PROGRAM), args);
    for (n, file) in [("1", "one field"), ("2", "two fields")] {
        invoke(
            &ordinary,
            &[
                "cartridge",
                "run",
                CART,
                "--fields",
                n,
                "--format",
                "json",
                "--retire-record",
                file,
            ],
        );
    }
    let build = ["map-build", "--no-sweep", CART, "one field", "--out"];
    tool(&[&build[..], &["old"]].concat());
    let live = |args: &[&str]| {
        invoke(
            &hybrid,
            &[&["cartridge", "run", CART, "--fields", "2"][..], args].concat(),
        )
    };
    let control = live(&["--record", "control"]);
    tool(&["native-plan", "old", CART, "before"]);
    let shallow = live(&[
        "--plan",
        "before",
        "--fallback-map",
        "old",
        "--fallback-record",
        "observations",
        "--record",
        RECORD,
    ]);
    w.put("trusted run", shallow.to_string());
    let result = tool(
        &[
            &build[..],
            &[
                "new",
                "--fallback-record",
                "observations",
                "trusted run",
                "--holdout",
                "two fields",
            ],
        ]
        .concat(),
    );
    tool(&["native-plan", "new", CART, "after"]);
    let full = live(&["--plan", "after", "--record", "full"]);
    assert_eq!(control["report"], shallow["report"]);
    assert_eq!(control["report"], full["report"]);
    for case in ["control/bus.log", "full/bus.log"] {
        assert_eq!(w.bytes(BUS), w.bytes(case));
    }

    let gpr = &control["report"]["cpu"]["gpr"];
    let [calls, total, returns] = [16, 17, 18].map(|i| n(&gpr[i]));
    assert_eq!(gpr[21], 4);
    assert!(returns > 10_000 && (calls == returns || calls == returns + 1));
    assert_eq!(total, 45 * returns); // 1 through 9, including the return slot
    let observed = w.read("observations");
    for (i, word) in CALLEE.into_iter().enumerate() {
        let row = json!([TARGET + 4 * i as u32, word, returns, 0, 0]);
        assert!(array(&observed["words"]).contains(&row));
    }
    let gain = CALLEE.len() as u64 * returns;
    let fallback = &result["fallback"];
    let [step] = array(&fallback["steps"]) else {
        panic!()
    };
    assert_eq!(step["partial"], false);
    assert!(n(&step["paths"]["mapped_built"]["stepped_inside"]) > 0);
    assert_eq!(
        step["mapped_unbuilt_by_reason"]["kseg1_outside_rdram"],
        step["paths"]["mapped_unbuilt"]
    );
    assert!(n(&step["paths"]["mapped_unbuilt"]["stepped_outside"]) > 0);
    let [original] = array(&fallback["original"]) else {
        panic!()
    };
    let holdout = &fallback["holdout"];
    assert_eq!(original["before"], original["after"]);
    for score in [original, holdout, &step["observed"]] {
        assert_eq!(score["lost"], json!({"exact":0,"masked":0}));
    }
    let fixed_gain: u64 = array(&w.read("two fields")["instructions"])
        .iter()
        .filter(|r| (TARGET..TARGET + 4 * CALLEE.len() as u32).contains(&(n(&r[0]) as u32)))
        .map(|r| n(&r[2]))
        .sum();
    assert!(fixed_gain > 0);
    assert_eq!(holdout["gained"], json!({"exact":fixed_gain,"masked":0}));
    assert_eq!(step["observed"]["gained"], json!({"exact":gain,"masked":0}));
    // Twenty handler retirements (five words, four faults) still lack image bytes.
    assert_eq!(
        n(&step["observed"]["retired"]) - n(&step["observed"]["after"]["exact"]),
        20
    );
    assert!(n(&shallow["share"]["compiled"]) > 0);
    assert_eq!(
        n(&full["share"]["compiled"]) - n(&shallow["share"]["compiled"]),
        gain
    );
    let line = format!("{TARGET:08x} {}", words(&CALLEE));
    let lines = |name: &str| {
        w.text(name)
            .lines()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
    };
    let mut expected = lines("before");
    assert!(expected.insert(line.clone()));
    assert_eq!(lines("after"), expected);
    let map: toml::Table = toml::from_str(&w.text("new")).unwrap();
    let mut found = Vec::new();
    for section in map["section"].as_array().unwrap() {
        for function in section["functions"].as_array().unwrap() {
            if function["vram"].as_integer() == Some(TARGET.into()) {
                let at = section["rom"].as_integer().unwrap() + i64::from(TARGET)
                    - section["vram"].as_integer().unwrap();
                found.push((
                    at,
                    function["basis"].as_str().unwrap(),
                    function["provenance"].as_str().unwrap(),
                ));
            }
        }
    }
    assert_eq!(
        found,
        [(i64::from(offset + TARGET - ENTRY), "retired", "inferred")]
    );
    let replay = |code: &str| {
        let result = invoke(
            &hybrid,
            &[
                "cartridge",
                "bus-replay",
                "--identity",
                IDENTITY,
                BUS,
                "--plan",
                code,
            ],
        );
        assert_eq!(result["checkpoints"], 2);
        assert_eq!(result["faults"], 4);
        n(&result["compiled"])
    };
    assert_eq!(replay("after") - replay("before"), gain);
    // Aggregate gains could come from another function. Exercise only
    // this one, then replace a single interior instruction in the plan.
    let stale = line.replace("26310005", "26310006");
    for (name, body, expected) in [("only", line, gain), ("stale", stale, 0)] {
        w.put(name, format!("{body}\n"));
        let single = live(&["--plan", name]);
        assert_eq!(single["report"], control["report"]);
        assert_eq!(single["share"]["compiled"], expected);
        assert_eq!(replay(name), expected);
    }
    println!(
        "rebuilt {gain} fallback retirements, {fixed_gain} exact on the fixed route, no loss, {gain} generated in isolation live and in replay, zero stale"
    );
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn a_mapped_callee_runs_through_its_uncached_address() {
    let w = Work::new();
    let mut code = route(false);
    // Change only the JALR destination. The same bytes are also reachable
    // at TARGET, but a plan for that alias must not catch this call.
    let load = code
        .windows(2)
        .position(|pair| pair == [0x3c0a_8001, 0x354a_0400])
        .unwrap();
    code[load] = 0x3c0a_a001;
    let (rom, offset) = production(&code, ENTRY);
    w.put(CART, rom);
    let run = |extra: &[&str]| w.invoke(&[&["run", CART, "--fields", "2"][..], extra].concat());
    let control = run(&[]);
    w.put(PLAN, format!("{TARGET:08x} {}\n", words(&CALLEE)));
    let alias = run(&["--plan", PLAN]);
    assert_eq!(alias["report"], control["report"]);
    assert_eq!(alias["share"]["compiled"], 0);
    let rom = offset + (TARGET - ENTRY);
    let size = 4 * CALLEE.len();
    w.put(MAP, format!("[[section]]\nname = \"loop\"\nrom = {rom}\nvram = 0xa0010400\nsize = {size}\nfunctions = [{{ name = \"sum\", vram = 0xa0010400, size = {size} }}]\n"));
    w.tool(&["native-plan", MAP, CART, "uncached"]);
    w.put("both", w.text(PLAN) + &w.text("uncached"));
    let full = run(&["--plan", "both"]);
    assert_eq!(full["report"], control["report"]);
    let gpr = &control["report"]["cpu"]["gpr"];
    let returns = n(&gpr[18]);
    assert!(returns > 10_000);
    assert_eq!(n(&gpr[17]), 45 * returns);
    assert_eq!(
        alias["share"]["stepped_outside"],
        full["share"]["stepped_outside"]
    );
    println!(
        "KSEG1 callee: {returns} returns, {} compiled retirements",
        full["share"]["compiled"]
    );
    assert_eq!(n(&full["share"]["compiled"]), returns * CALLEE.len() as u64);
}
